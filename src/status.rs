//! Read evidence for commits and branches without running the gate.
use super::*;
use crate::evaluate::{Gap, GapCode, Scope};
use std::cell::RefCell;

/// `sykli status --commit REV`: every receipt of REV's tree this clone
/// keeps, judged for REV by the code `verify --commit` uses, and the runs
/// of that tree (`sykli-commit-status.v1`). A receipt that verifies for REV
/// now, passed or failed, is current; every other receipt of that tree is
/// historical: kept and shown, never current evidence. Git is asked once
/// (one `cat-file --batch` for the commit, its contract and inputs), and
/// receipts are read from disk.
///
/// A current receipt is `recorded` when its run concluded with it in this
/// clone's journal (a pruned run's tombstone counts). The verdict follows
/// one rule: a failure is never hidden by a pass. The newest recorded result
/// for REV's tree and contract decides, so a rerun that passes after a
/// failure passes, and a failure after a pass fails. A result no run recorded
/// has only the time it claims: it never outranks a recorded failure,
/// whatever that time, and a failure it claims after the newest recorded pass
/// is not ignored either; either way the verdict is `conflict`, and
/// `conflict` says why. With no recorded result, the newest receipt decides.
/// WP-02 (ratified 2026-12-25): unreadable or missing evidence is a
/// structured gap, not silent coverage — a current-affecting gap refuses the
/// v1 document (exit 2) and makes branch proof `unknown`; a concluded run
/// whose receipt is gone is a gap whether it passed or failed.
#[cfg(unix)]
pub(super) fn commit_status(rev: &str, contract_path: &Path) -> Result<serde_json::Value, String> {
    // WP-02 D: the shadow v2 projector is opt-in and default off; the
    // branch surface never takes it (it stays v1).
    let v2 = std::env::var_os("SYKLI_COMMIT_STATUS_V2").is_some_and(|value| value == "1");
    // CL-02-S S-7: the shadow proof envelope projector is opt-in and default
    // off too; the branch surface never takes it (proofs are emitted from
    // the --commit surface only).
    let proof = std::env::var_os(crate::proof::PROOF_GATE).is_some_and(|value| value == "1");
    commit_status_shadow(rev, contract_path, Shadow { v2, proof })
}

/// The same judgment with no shadow projector at all: the stable v1
/// document and no write of any kind. The proof projector publishes
/// envelopes under the common git directory, so a read-only consumer
/// (`status --pr`, whose contract is read-only) must never take it, whatever
/// the environment says (review finding 2026-12-29).
#[cfg(unix)]
pub(super) fn commit_status_read_only(
    rev: &str,
    contract_path: &Path,
) -> Result<serde_json::Value, String> {
    commit_status_shadow(
        rev,
        contract_path,
        Shadow {
            v2: false,
            proof: false,
        },
    )
}

#[cfg(unix)]
fn commit_status_shadow(
    rev: &str,
    contract_path: &Path,
    shadow: Shadow,
) -> Result<serde_json::Value, String> {
    let repository = repo::repository()
        .map_err(|_| "not inside a git repository; --commit names a commit".to_string())?;
    let (kept_paths, gaps) = kept_receipt_paths(repository);
    let (judged, at) = commit_facts(repository, rev, contract_path)?;
    status_of(
        &judged,
        &at,
        contract_path,
        &kept_paths,
        repository,
        shadow,
        gaps,
    )
}

/// A receipt this clone keeps, read: where it is, its bytes, and what it says.
#[cfg(unix)]
struct Kept {
    path: PathBuf,
    bytes: Vec<u8>,
    receipt: serde_json::Value,
}

/// Why a kept receipt could not be read. `not_found` marks a path that is
/// simply absent. Absence is skipped only for paths nothing required
/// (the optional receipt.json); a directory-listed path that vanishes
/// before the read is still a gap. Every other failure is a ratified gap,
/// never silent coverage. The message is path-free at the source (callers
/// name the record basename); `sanitize` remains as defense in depth.
#[cfg(unix)]
struct ReadFailure {
    not_found: bool,
    message: String,
}

#[cfg(unix)]
fn read_kept(path: PathBuf) -> Result<Kept, ReadFailure> {
    let bytes = fs::read(&path).map_err(|error| ReadFailure {
        not_found: error.kind() == std::io::ErrorKind::NotFound,
        message: error.to_string(),
    })?;
    let receipt = serde_json::from_slice(&bytes).map_err(|error| ReadFailure {
        not_found: false,
        message: error.to_string(),
    })?;
    Ok(Kept {
        path,
        bytes,
        receipt,
    })
}

/// The receipt paths this clone keeps, with whether each is required to
/// exist: the optional `.sykli/receipt.json`, then every `*.json` a receipts
/// directory lists. Directories that exist but cannot be read are ratified
/// H1 clone-wide gaps, never silent coverage; absent directories are normal.
#[cfg(unix)]
fn kept_receipt_paths(repository: &repo::Repository) -> (Vec<(PathBuf, bool)>, Vec<Gap>) {
    let mut paths = vec![(repository.root.join(".sykli/receipt.json"), false)];
    let mut gaps = Vec::new();
    for directory in [
        repository.root.join(".sykli/receipts"),
        repository.common_dir.join("sykli/receipts"),
    ] {
        match fs::read_dir(&directory) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => {
                            let path = entry.path();
                            if path.extension().is_some_and(|ext| ext == "json") {
                                paths.push((path, true));
                            }
                        }
                        Err(error) => gaps.push(Gap {
                            code: GapCode::EvaluationError,
                            scope: Scope::CloneUnknown,
                            affects_current: true,
                            run: None,
                            record: None,
                            path: None,
                            message: format!(
                                "a kept receipts directory entry cannot be read ({error}), so what evidence exists is unknown"
                            ),
                        }),
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => gaps.push(Gap {
                code: GapCode::EvaluationError,
                scope: Scope::CloneUnknown,
                affects_current: true,
                run: None,
                record: None,
                path: None,
                message: format!(
                    "the kept receipts directory cannot be read ({error}), so what evidence exists is unknown"
                ),
            }),
        }
    }
    (paths, gaps)
}

/// Which shadow projectors of the one evaluation are enabled (X-2: every
/// one default off, each opt-in by its own variable).
#[cfg(unix)]
#[derive(Clone, Copy, Default)]
struct Shadow {
    /// The `sykli-commit-status.v2` document (WP-02 D,
    /// `SYKLI_COMMIT_STATUS_V2=1`).
    v2: bool,
    /// The `sykli-proof.v1` envelope (CL-02-S S-2/S-7,
    /// `SYKLI_PROOF_ENVELOPES=1`).
    proof: bool,
}

/// `status --commit` for a commit whose facts are read, judging the
/// receipts `kept_paths` name and those of the runs of its tree.
///
/// WP-02 B3+C: the evaluation records structured gaps (the ratified
/// taxonomy) and selects the verdict with the pure `select`. A
/// current-affecting gap refuses the v1 document — the CLI maps this Err
/// to exit 2 — naming only the ratified safe identifiers; the branch
/// surface maps the same Err to proof `unknown` plus a warning, retaining
/// every readable branch and warning.
#[cfg(unix)]
fn status_of(
    judged: &Judged,
    at: &CommitAt,
    contract_path: &Path,
    kept_paths: &[(PathBuf, bool)],
    repository: &repo::Repository,
    shadow: Shadow,
    gaps: Vec<Gap>,
) -> Result<serde_json::Value, String> {
    // CL-02-S S-5: the world reads are captured up front into the adapter,
    // then the pure `evaluate` judges what it captured.
    let capture = capture(at, kept_paths, repository)?;
    evaluate(
        judged,
        at,
        contract_path,
        repository,
        shadow,
        gaps,
        &capture,
    )
}

/// The world reads of one `status --commit` evaluation, captured up front
/// (CL-02-S S-5, sykli#168): the private roots every emitted string is
/// sanitized against, the repository root's spellings for a pure
/// repo-relative lookup, the runs of the evaluated tree, and every kept
/// receipt read. `status_of` builds this adapter, then the pure `evaluate`
/// judges what it captured. The two expensive per-receipt reads — a run's
/// journal (`known`) and a receipt's judgement (`judge`) — stay lazy and
/// memoized here, so the read SET is exactly the pre-split one: eager
/// judging would judge every tree's receipts per commit, a measurable
/// branch_status regression (the rejected alternative).
#[cfg(unix)]
struct Capture {
    /// The private roots every emitted string is sanitized against.
    roots: Vec<String>,
    /// The repository root, raw and canonical, for a pure repo_relative.
    root_spellings: Vec<String>,
    /// The runs of the evaluated tree, with the listing's clone-unknown gaps.
    listing: runs::RunsOfTree,
    /// Every kept receipt read (both read loops), in read order.
    kept: Vec<Kept>,
    /// The digests of every receipt read successfully.
    read_ok: HashSet<String>,
    /// The gaps the first read loop recorded (its unreadable receipts); the
    /// listing's own gaps stay in `listing`.
    read_gaps: Vec<Gap>,
    /// Memoized `runs::known` per run id.
    known: RefCell<HashMap<String, Result<runs::Known, String>>>,
    /// Memoized `judge` per spelled receipt path.
    judge: RefCell<HashMap<PathBuf, Result<Vec<Check>, String>>>,
    /// Memoized `spelled` per kept-receipt path.
    spelled: RefCell<HashMap<PathBuf, PathBuf>>,
    /// Test-only: when frozen, a cache miss answers Err (or, for `spelled`,
    /// the path unchanged) instead of reading the file system, so a unit
    /// test pins the exact read set `evaluate` relies on.
    frozen: bool,
}

#[cfg(unix)]
impl Capture {
    /// `runs::known`, memoized: a run's journal is read only when a judged
    /// receipt names it, exactly as before the split, and its Err still
    /// aborts the evaluation at the same point. A frozen capture answers a
    /// miss with Err instead of reading the journal.
    fn known(&self, run: &str) -> Result<runs::Known, String> {
        if let Some(cached) = self.known.borrow().get(run) {
            return cached.clone();
        }
        if self.frozen {
            return Err(format!("frozen capture: no journal captured for run {run}"));
        }
        let result = runs::known(run);
        self.known
            .borrow_mut()
            .insert(run.to_owned(), result.clone());
        result
    }

    /// `judge`, memoized per spelled receipt path. Its Err never propagates
    /// (the caller records an `unverifiable` entry), before the split and
    /// now. A frozen capture answers a miss with Err instead of reading the
    /// receipt.
    fn judge(&self, judged: &Judged, at: &CommitAt, path: &Path) -> Result<Vec<Check>, String> {
        if let Some(cached) = self.judge.borrow().get(path) {
            return cached.clone();
        }
        if self.frozen {
            return Err(format!(
                "frozen capture: no judgement captured for receipt {}",
                path.display()
            ));
        }
        let result = crate::judge(path, Ok((judged, at)));
        self.judge
            .borrow_mut()
            .insert(path.to_path_buf(), result.clone());
        result
    }

    /// `spelled`, memoized. A frozen capture answers a miss with the path
    /// unchanged — `spelled`'s own fallback when a path does not resolve —
    /// without touching the file system.
    fn spelled(&self, path: &Path) -> PathBuf {
        if let Some(cached) = self.spelled.borrow().get(path) {
            return cached.clone();
        }
        if self.frozen {
            return path.to_path_buf();
        }
        let result = crate::spelled(path);
        self.spelled
            .borrow_mut()
            .insert(path.to_path_buf(), result.clone());
        result
    }
}

#[cfg(test)]
impl Capture {
    /// A frozen capture for the purity pins (CL-02-S S-5): every read
    /// `evaluate` may rely on is pre-filled, and any cache MISS answers Err
    /// (or, for `spelled`, the path unchanged) instead of reading the file
    /// system — so a test that gets a judgement or verdict it did not pin
    /// fails loudly, which is what makes this a pin on the read set and not
    /// just on the output.
    fn frozen(
        listing: runs::RunsOfTree,
        kept: Vec<Kept>,
        read_ok: HashSet<String>,
        read_gaps: Vec<Gap>,
        known: HashMap<String, Result<runs::Known, String>>,
        judge: HashMap<PathBuf, Result<Vec<Check>, String>>,
    ) -> Self {
        Self {
            roots: Vec::new(),
            root_spellings: vec!["/repo".to_owned()],
            listing,
            kept,
            read_ok,
            read_gaps,
            known: RefCell::new(known),
            judge: RefCell::new(judge),
            spelled: RefCell::new(HashMap::new()),
            frozen: true,
        }
    }
}

/// Capture the world reads of one evaluation (CL-02-S S-5): the private
/// roots, the repository root's spellings, the runs of the evaluated tree,
/// and every kept receipt (both read loops), recording unreadable ones as
/// gaps instead of dropping them silently (ratified H1). This is the
/// adapter half of the split — it reads the file system and git exactly as
/// the pre-split `status_of` did, in the same order; the pure `evaluate`
/// does the judging.
#[cfg(unix)]
fn capture(
    at: &CommitAt,
    kept_paths: &[(PathBuf, bool)],
    repository: &repo::Repository,
) -> Result<Capture, String> {
    let roots = crate::evaluate::private_roots(repository);
    let root_spellings = crate::evaluate::repo_relative_roots(repository);
    let listing = runs::runs_of_tree(&at.tree)?;

    // The receipt paths this tree's own runs claim (the worktree copy and
    // the copy each run kept in its own directory). An unreadable file at
    // a claimed path is tree-known evidence: the walk below attributes it
    // to its run. Any OTHER unreadable kept receipt names no trustworthy
    // tree, which ratified H1 fails closed clone-wide.
    let claimed: Vec<PathBuf> = listing
        .runs
        .iter()
        .flat_map(|run| {
            [
                &run.status["receipt"]["path"],
                &run.status["receipt"]["kept"]["path"],
            ]
            .into_iter()
            .filter_map(|path| path.as_str().map(PathBuf::from))
        })
        .collect();
    // Review fix (first adversarial review): spelling-insensitive — the
    // claimed paths come from run status JSONs and the kept paths from
    // read_dir(repository.root.join(..)), and a /var vs /private/var
    // spelling mismatch must not misclassify a tree-known receipt as
    // unclaimed (which would wrongly scope it clone-wide).
    let is_claimed = |path: &PathBuf| {
        claimed.iter().any(|claimed| {
            claimed == path
                || match (claimed.canonicalize(), path.canonicalize()) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                }
        })
    };

    // Read the kept receipts, recording unreadable ones as gaps instead of
    // dropping them silently (ratified H1). `required` marks paths a
    // directory listing promised; the optional receipt.json may be absent.
    let mut kept = Vec::new();
    let mut read_ok = HashSet::new();
    let mut read_gaps = Vec::new();
    for (path, required) in kept_paths {
        match read_kept(path.clone()) {
            Ok(receipt) => {
                // Review fix (second adversarial review, blocking B3, and
                // its re-review follow-up): a kept receipt must name a
                // well-formed tree oid in this clone's format. One that
                // names none — missing, not a string, empty, not hex, or
                // the wrong length — is corrupt evidence, not another
                // tree's receipt: the tree filter below would silently
                // discard it. Treated exactly like an unreadable file: a
                // claimed path stays with the walk, which attributes it to
                // the claiming run; unclaimed, it names no trustworthy
                // tree, so ratified H1 fails closed clone-wide. A
                // well-formed oid of a different tree is that tree's
                // evidence and stays out of this evaluation, as before.
                let well_formed =
                    receipt.receipt["subject"]["tree_oid"]
                        .as_str()
                        .is_some_and(|oid| {
                            oid.len() == at.tree.len() && oid.bytes().all(|b| b.is_ascii_hexdigit())
                        });
                if !well_formed {
                    if !is_claimed(path) {
                        let record = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        read_gaps.push(Gap {
                            code: GapCode::UnreadableReceipt,
                            scope: Scope::CloneUnknown,
                            affects_current: true,
                            run: None,
                            record: Some(record.clone()),
                            path: crate::evaluate::repo_relative_from(path, &root_spellings),
                            message: crate::evaluate::sanitize(
                                &format!(
                                    "{record}: not a receipt document (no well-formed subject tree oid), so what evidence exists is unknown"
                                ),
                                &roots,
                            ),
                        });
                    }
                    continue;
                }
                read_ok.insert(sha256(&receipt.bytes));
                kept.push(receipt);
            }
            Err(failure) => {
                if !*required && failure.not_found {
                    continue;
                }
                if is_claimed(path) {
                    // Tree-known: the walk below attributes the failure to
                    // the run that claims this path.
                    continue;
                }
                let record = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                read_gaps.push(Gap {
                    code: GapCode::UnreadableReceipt,
                    // An unreadable kept receipt names no tree and no run:
                    // ratified H1 scopes it clone-wide and current-affecting.
                    scope: Scope::CloneUnknown,
                    affects_current: true,
                    run: None,
                    record: Some(record.clone()),
                    path: crate::evaluate::repo_relative_from(path, &root_spellings),
                    message: crate::evaluate::sanitize(
                        &format!("{record}: {}", failure.message),
                        &roots,
                    ),
                });
            }
        }
    }

    // The receipts of the runs of this tree, read per run: a copy no
    // directory listing named (the copy a run kept in its own directory)
    // is still evidence, and every digest read here counts toward that
    // run's receipt being readable in the walk below.
    for run_state in &listing.runs {
        let status = &run_state.status;
        for path in [
            &status["receipt"]["path"],
            &status["receipt"]["kept"]["path"],
        ] {
            let Some(path) = path.as_str() else { continue };
            if let Ok(receipt) = read_kept(PathBuf::from(path)) {
                read_ok.insert(sha256(&receipt.bytes));
                kept.push(receipt);
            }
        }
    }

    Ok(Capture {
        roots,
        root_spellings,
        listing,
        kept,
        read_ok,
        read_gaps,
        known: RefCell::new(HashMap::new()),
        judge: RefCell::new(HashMap::new()),
        spelled: RefCell::new(HashMap::new()),
        frozen: false,
    })
}

/// The pure judging half of `status --commit` (CL-02-S S-5): every read
/// goes through the captured `capture` — memoized `known`/`judge`/`spelled`,
/// the captured roots for `sanitize`, and the pure `repo_relative_from` —
/// so this function touches no file system and no git itself. The loop
/// structure is the pre-split one, so the read SET is unchanged. The
/// projectors (`project_v2`, the proof emission) remain emission adapters
/// and still take the repository.
#[cfg(unix)]
fn evaluate(
    judged: &Judged,
    at: &CommitAt,
    contract_path: &Path,
    repository: &repo::Repository,
    shadow: Shadow,
    mut gaps: Vec<Gap>,
    capture: &Capture,
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let roots = capture.roots.clone();
    let listing = &capture.listing;
    let read_ok = &capture.read_ok;
    // The legacy unreadable_runs projection of the listing's clone-unknown
    // gaps, captured before they join the evaluation (emitted documents
    // never carry a current-affecting gap: those refuse at the verdict,
    // below).
    let unreadable_runs: Vec<serde_json::Value> = listing
        .gaps
        .iter()
        .map(crate::evaluate::Gap::to_legacy_unreadable_run)
        .collect();
    // Gap order is the pre-split one: the caller's gaps, then the listing's,
    // then the first read loop's; the supersession walk below appends its own.
    gaps.extend(listing.gaps.iter().cloned());
    gaps.extend(capture.read_gaps.iter().cloned());

    let mut seen = HashSet::new();
    let mut current = Vec::new();
    let mut historical = Vec::new();
    for Kept {
        path,
        bytes,
        receipt,
    } in &capture.kept
    {
        if receipt["subject"]["tree_oid"].as_str() != Some(at.tree.as_str()) {
            continue;
        }
        let digest = sha256(bytes);
        if !seen.insert(digest.clone()) {
            continue;
        }
        let path = capture.spelled(path);
        // A receipt whose run this clone keeps (or pruned) counts only once
        // that run has concluded with it: a coordinator stopped, or fenced
        // off, between the receipt and its conclusion did not finish the
        // run. One whose run's journal cannot be read is not current either.
        let mut retried = Vec::new();
        let named = match receipt["run"].as_str() {
            Some(run) => Some((run, capture.known(run)?)),
            None => None,
        };
        let not_judged = match &named {
            Some((run, runs::Known::Kept(Ok(status)))) => {
                let state = status["state"].as_str().unwrap_or("?");
                if state != "completed" {
                    Some((
                        "unconcluded",
                        format!("its run {run} has not concluded with it (the run is {state})"),
                    ))
                } else if status["receipt"]["digest"] != digest.as_str() {
                    Some((
                        "unrecorded",
                        format!(
                            "its run {run} concluded with another receipt ({})",
                            status["receipt"]["digest"].as_str().unwrap_or("?")
                        ),
                    ))
                } else {
                    retried = status["tasks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|task| task["attempts"].as_array().is_some_and(|a| a.len() > 1))
                        .map(|task| task["name"].clone())
                        .collect();
                    None
                }
            }
            Some((run, runs::Known::Kept(Err(error)))) => Some((
                "unconcluded",
                format!("its run {run}'s journal cannot be read: {error}"),
            )),
            Some((run, runs::Known::Pruned(note))) => {
                if note["receipt"]["digest"] == digest.as_str() {
                    None
                } else if note["state"] == "completed" {
                    Some((
                        "unrecorded",
                        format!("its run {run} concluded with another receipt, and was pruned"),
                    ))
                } else {
                    Some((
                        "unconcluded",
                        format!(
                            "its run {run} was pruned without concluding with it (it was {})",
                            note["state"].as_str().unwrap_or("?")
                        ),
                    ))
                }
            }
            Some((_, runs::Known::Unknown)) | None => None,
        };
        let recorded = not_judged.is_none()
            && matches!(
                named,
                Some((_, runs::Known::Kept(Ok(_)) | runs::Known::Pruned(_)))
            );
        let (judgement, stage, refusal_line) = match not_judged {
            Some((judgement, why)) => (judgement, None, Some(why)),
            None => match capture.judge(judged, at, &path) {
                Ok(checks) => match checks.iter().find(|check| !check.ok) {
                    None => ("verified", None, None),
                    Some(first) => (
                        match first.name {
                            "selection" => "partial",
                            "outcome" => "failed",
                            _ if first.failure_code == NOT_VERIFIABLE => "unverifiable",
                            _ => "not-applicable",
                        },
                        Some(first.name),
                        Some(refusal(first)),
                    ),
                },
                Err(error) => ("unverifiable", None, Some(error)),
            },
        };
        let entry = json!({
            "receipt": path,
            "digest": digest,
            "run": receipt["run"],
            "started_at_ms": receipt["started_at_ms"],
            "outcome": receipt["outcome"],
            "judgement": judgement,
            "stage": stage,
            // Ratified M1: refusal text names safe identifiers, never an
            // absolute private path (the receipt fields keep their legacy
            // absolute spelling; only the text is sanitized).
            "refusal": refusal_line.map(|line| crate::evaluate::sanitize(&line, &roots)),
            "recorded": recorded,
            "retried": retried,
        });
        if matches!(judgement, "verified" | "partial" | "failed") {
            current.push(entry);
        } else {
            historical.push(entry);
        }
    }
    let newest_first = |entries: &mut Vec<serde_json::Value>| {
        entries.sort_by_key(|entry| std::cmp::Reverse(entry["started_at_ms"].as_u64()));
    };
    newest_first(&mut current);
    newest_first(&mut historical);

    // Review fix (second adversarial review, blocking B2): only a run whose
    // concluded receipt covers the FULL contract selection may supersede
    // gaps. The ratified rule lets "a newer complete readable run"
    // supersede older evidence; a partial or empty selection provides no
    // full proof, so it never clears another run's gap — recorded here as
    // an interpretation for the owner register, in the fail-closed
    // direction (narrower supersession means more unknowns, never fewer),
    // as item 13 recorded the contract scope. The walk above has judged
    // every readable receipt of this tree: a run is complete when its
    // recorded digest was judged `verified` or `failed` — full selection,
    // readable, applying to this commit — and never when `partial` or
    // unjudged.
    let full_proof: HashSet<&str> = current
        .iter()
        .chain(historical.iter())
        .filter(|entry| matches!(entry["judgement"].as_str(), Some("verified" | "failed")))
        .filter_map(|entry| entry["digest"].as_str())
        .collect();

    // WP-02 B3: the ratified supersession walk over this tree's runs. A
    // complete readable run (journal read, concluded, its receipt digest
    // read, full selection per full_proof above) supersedes the gaps of
    // every run it is STRICTLY newer than;
    // a gap wins a started_at_ms tie, and the clone-unknown gaps are never
    // superseded by any run (ratified H1 store-wide clearance, 2026-12-25).
    //
    // Review fix (first adversarial review, MEDIUM): the walk is scoped to
    // the EVALUATED CONTRACT as well as the tree. The evaluation judges
    // receipts per contract, and the pre-WP-02 extend block was
    // contract-scoped (run["contract_digest"] == judged.hash); a run under
    // another contract is not evidence about this one, so it must neither
    // create nor clear this contract's gaps. The ratified text says "same
    // tree" without addressing multi-contract trees — recorded here as an
    // interpretation for the owner register, in the fail-closed direction
    // (narrower supersession means more unknowns, never fewer). The
    // contract hash comes from the run's first record, the same record the
    // tree filter already trusts.
    struct RunFacts {
        run: String,
        started: u64,
        concluded: bool,
        journal_readable: bool,
        receipt_ok: bool,
        /// B2: the concluded receipt was judged full-coverage (verified or
        /// failed), so this run may supersede older gaps.
        complete: bool,
        digest: String,
        receipt_path: Option<String>,
        outcome: String,
        error: Option<String>,
        contract_hash: String,
    }
    let facts = listing
        .runs
        .iter()
        .map(|run_state| {
            let status = &run_state.status;
            let digest = status["receipt"]["digest"]
                .as_str()
                .unwrap_or("")
                .to_string();
            RunFacts {
                run: status["run"].as_str().unwrap_or("?").to_string(),
                started: run_state.started_at_ms,
                concluded: status["state"].as_str() == Some("completed"),
                journal_readable: run_state.journal_readable,
                receipt_ok: !digest.is_empty() && read_ok.contains(&digest),
                complete: full_proof.contains(digest.as_str()),
                digest,
                receipt_path: status["receipt"]["path"].as_str().map(str::to_string),
                outcome: status["outcome"].as_str().unwrap_or("?").to_string(),
                error: status["error"].as_str().map(str::to_string),
                contract_hash: run_state.contract_hash.clone(),
            }
        })
        .collect::<Vec<_>>();
    // Only runs of the EVALUATED contract create gaps and supersede them.
    let of_contract = |fact: &&RunFacts| fact.contract_hash == judged.hash;
    let newest_complete = facts
        .iter()
        .filter(of_contract)
        .filter(|fact| fact.concluded && fact.journal_readable && fact.receipt_ok && fact.complete)
        .map(|fact| fact.started)
        .max();
    for fact in facts.iter().filter(of_contract) {
        // Current-affecting unless a complete readable run of this contract
        // is strictly newer: a gap wins a started_at_ms tie (ratified
        // 2026-12-25), pinned pure by gap_is_current's unit tests.
        let affects_current = crate::evaluate::gap_is_current(newest_complete, fact.started);
        if !fact.journal_readable {
            gaps.push(Gap {
                code: GapCode::UnreadableJournal,
                scope: Scope::Tree,
                affects_current,
                run: Some(fact.run.clone()),
                record: None,
                path: None,
                message: crate::evaluate::sanitize(
                    &format!(
                        "its journal cannot be read: {}",
                        fact.error.as_deref().unwrap_or("?")
                    ),
                    &roots,
                ),
            });
        }
        if fact.concluded && !fact.receipt_ok {
            // Ratified M5/L5: a gap whether the run passed or failed; the
            // old passed-versus-failed asymmetry (the extend block) is gone.
            gaps.push(Gap {
                code: GapCode::UnreadableReceipt,
                scope: Scope::Tree,
                affects_current,
                run: Some(fact.run.clone()),
                record: Some(format!("rcpt_{}.json", fact.digest)),
                path: fact.receipt_path.as_deref().and_then(|path| {
                    crate::evaluate::repo_relative_from(Path::new(path), &capture.root_spellings)
                }),
                message: format!(
                    "its receipt is missing (the run concluded {})",
                    fact.outcome
                ),
            });
        }
    }

    // Evidence for the pure selector: the current receipts, as today.
    let evidence: Vec<crate::evaluate::Evidence> = current
        .iter()
        .filter(|entry| entry["judgement"] != "partial")
        .map(|entry| crate::evaluate::Evidence {
            passed: entry["judgement"] == "verified",
            recorded: entry["recorded"] == true,
            at: entry["started_at_ms"].as_u64().unwrap_or(0),
            run: entry["run"].as_str().unwrap_or("?").to_string(),
            what: format!(
                "receipt {}",
                entry["digest"]
                    .as_str()
                    .unwrap_or("?")
                    .chars()
                    .take(12)
                    .collect::<String>()
            ),
        })
        .collect();
    let run_values: Vec<&serde_json::Value> = listing.runs.iter().map(|run| &run.status).collect();
    let running = run_values
        .iter()
        .any(|run| matches!(run["state"].as_str(), Some("requested" | "running")));
    let partial = current.iter().any(|entry| entry["judgement"] == "partial");
    let (verdict, conflict) = crate::evaluate::select(&evidence, &gaps, running, partial);

    // CL-02-S S-2+S-7: the shadow proof envelope projector — opt-in via
    // SYKLI_PROOF_ENVELOPES=1, default off (X-2). One evaluation feeds the
    // v1, shadow-v2 and proof projectors: the proof reuses the v2
    // projection, already sanitized (X-6), and publishes content-addressed
    // under <common>/sykli/proofs/ (S-2). A publish failure never changes
    // this command's document or exit code (X-7): the shadow says so on
    // stderr and the surface answers exactly as without it.
    if shadow.proof {
        let document = project_v2(ShadowV2 {
            judged,
            at,
            contract_path,
            repository,
            verdict,
            conflict: conflict.clone(),
            gaps: &gaps,
            current: &current,
            historical: &historical,
            listing,
        });
        if let Err(error) = emit_proof(repository, judged, at, &document) {
            eprintln!("sykli: the shadow proof envelope was not published: {error}");
        }
    }

    // WP-02 D: the shadow v2 projector emits this same evaluation with the
    // ratified envelope — verdict `unknown` and `evidence_gaps` included —
    // instead of refusing: v2 has a native unknown token, v1 does not.
    if shadow.v2 {
        return Ok(project_v2(ShadowV2 {
            judged,
            at,
            contract_path,
            repository,
            verdict,
            conflict,
            gaps: &gaps,
            current: &current,
            historical: &historical,
            listing,
        }));
    }

    // Ratified C: a current-affecting gap refuses the v1 document. The CLI
    // maps this Err to exit 2; the branch surface maps it to proof `unknown`
    // plus a warning. Safe identifiers only, no absolute private paths.
    if verdict == crate::evaluate::Verdict::Unknown {
        let said = gaps
            .iter()
            .filter(|gap| gap.affects_current)
            .map(crate::evaluate::Gap::describe)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(crate::evaluate::sanitize(
            &format!("current proof is unknown: {said}"),
            &roots,
        ));
    }
    let verdict = verdict.legacy_token();
    let conflict = conflict.map(|message| crate::evaluate::sanitize(&message, &roots));

    // Every result for REV, as today: current and historical receipts, and
    // the runs of the tree with their tasks and attempts.
    let runs = run_values
        .iter()
        .map(|run| {
            json!({
                "run": run["run"],
                "state": run["state"],
                "outcome": run["outcome"],
                "dirty": run["subject"]["dirty"],
                "receipt": run["receipt"],
                "tasks": run["tasks"].as_array().into_iter().flatten()
                    .map(|task| json!({
                        "name": task["name"],
                        "state": task["state"],
                        // Every attempt's outcome, oldest first: a pass that
                        // came only after a lost or interrupted attempt says so.
                        "attempts": task["attempts"].as_array().into_iter().flatten()
                            .map(|attempt| attempt["outcome"].as_str().unwrap_or("running"))
                            .collect::<Vec<_>>(),
                    }))
                    .collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();

    Ok(json!({
        "schema": "sykli-commit-status.v1",
        "commit": at.id,
        "tree": at.tree,
        "contract": {"path": contract_path, "hash": judged.hash},
        "verdict": verdict,
        "conflict": conflict,
        "current": current,
        "historical": historical,
        "runs": runs,
        "unreadable_runs": unreadable_runs,
        "trust": TRUST,
    }))
}

/// CL-02-S S-2: publish the shadow proof envelope of one evaluation, and
/// return its id. The facts come from the shadow v2 projection of the same
/// evaluation (one evaluation, three projectors), so every string is already
/// sanitized (X-6); the input snapshot (S-1) names what the evaluation read.
#[cfg(unix)]
fn emit_proof(
    repository: &repo::Repository,
    judged: &Judged,
    at: &CommitAt,
    document: &serde_json::Value,
) -> Result<String, String> {
    let facts = proof_facts(repository, judged, at, document);
    let (value, bytes) = crate::proof::proof_envelope(&facts)?;
    let id = value["id"].as_str().unwrap_or("?").to_owned();
    crate::proof::publish_proof(&repository.common_dir, &id, &bytes)?;
    Ok(id)
}

/// The proof envelope's facts (S-2) from the shadow v2 projection of the
/// evaluation and the facts the evaluation read. The snapshot (S-1) names
/// the contract (repo-relative path, hash, lock file digest), the tree, each
/// task's declared inputs as the commit stores them, the semantic evaluator
/// identity (S-4) and the evidence references — every piece of evidence the
/// evaluation read: the judged receipts' digests, the runs with their state
/// and start time, and the gaps. Status probes no runtime, so the snapshot
/// carries none. Every string copied from raw evidence — a contract's task
/// names above all — is sanitized like the v2 projector sanitizes it (X-6):
/// a contract whose task name is a path must not smuggle an absolute path
/// into the proof.
#[cfg(unix)]
fn proof_facts(
    repository: &repo::Repository,
    judged: &Judged,
    at: &CommitAt,
    document: &serde_json::Value,
) -> crate::proof::ProofFacts {
    let roots = sanitized_roots(repository);
    let tasks = judged
        .contract
        .tasks
        .iter()
        .map(|task| {
            let mut inputs = std::collections::BTreeMap::new();
            if let Some(read) = &at.inputs {
                if let Some(declared) = read.tasks.get(&task.name) {
                    for (name, path) in declared {
                        if let Some(digest) = read.stored.get(path) {
                            inputs.insert(safe_with(&roots, name), digest.clone());
                        }
                    }
                }
            }
            crate::proof::SnapshotTask {
                name: safe_with(&roots, &task.name),
                inputs,
                inherited: std::collections::BTreeMap::new(),
                contract_inputs: std::collections::BTreeMap::new(),
            }
        })
        .collect();
    // The evidence references name everything the evaluation read, so two
    // evaluations that produced different verdicts never share a snapshot
    // identity: the judged receipts by digest, the runs by id, state and
    // start time (a running task or an unreadable receipt changes the
    // verdict without changing any receipt), and the gaps by code, scope,
    // run and record. Every component comes from the sanitized projection.
    let mut evidence = Vec::new();
    for entry in document["current"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(document["historical"].as_array().into_iter().flatten())
    {
        if let Some(digest) = entry["digest"].as_str() {
            evidence.push(format!("receipt:{digest}"));
        }
    }
    for run in document["runs"].as_array().into_iter().flatten() {
        evidence.push(format!(
            "run:{}:{}:{}",
            run["run"].as_str().unwrap_or("?"),
            run["state"].as_str().unwrap_or("?"),
            run["started_at_ms"].as_u64().unwrap_or(0)
        ));
    }
    for gap in document["evidence_gaps"].as_array().into_iter().flatten() {
        evidence.push(format!(
            "gap:{}:{}:{}:{}",
            gap["code"].as_str().unwrap_or("?"),
            gap["scope"].as_str().unwrap_or("?"),
            gap["run"].as_str().unwrap_or("-"),
            gap["record"].as_str().unwrap_or("-")
        ));
    }
    evidence.sort();
    evidence.dedup();
    let contract_path = document["contract"]["path"].as_str().map(str::to_owned);
    crate::proof::ProofFacts {
        commit: document["commit"].as_str().unwrap_or("?").to_owned(),
        tree: at.tree.clone(),
        contract_path: contract_path.clone(),
        contract_hash: judged.hash.clone(),
        lock_digest: judged.lock_digest.clone(),
        verdict: document["verdict"].as_str().unwrap_or("unknown").to_owned(),
        conflict: document["conflict"].as_str().map(str::to_owned),
        trust: document["trust"].as_str().unwrap_or("").to_owned(),
        gaps: document["evidence_gaps"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        current: document["current"].as_array().cloned().unwrap_or_default(),
        historical: document["historical"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        runs: document["runs"].as_array().cloned().unwrap_or_default(),
        snapshot: crate::proof::InputSnapshot::new(
            crate::proof::SnapshotContract {
                path: contract_path,
                hash: judged.hash.clone(),
                lock_digest: judged.lock_digest.clone(),
            },
            Some(at.tree.clone()),
            tasks,
            None,
            evidence,
        ),
        observed_at: crate::proof::now_rfc3339(),
        recorded_at: crate::proof::now_rfc3339(),
    }
}

/// The shadow `sykli-commit-status.v2` projector (WP-02 D): opt-in via
/// `SYKLI_COMMIT_STATUS_V2=1`, default off, draft shape ratified
/// 2026-12-25 (§9 decisions 10-11). One evaluation feeds both projectors:
/// this reads the same records the v1 projector reads, and emits instead
/// of refusing — v2 has a native `unknown` verdict and `evidence_gaps`.
/// No absolute path appears anywhere: `path` fields are repo-relative or
/// null, and every message is sanitized. `stale` is never emitted (legacy
/// recognition only). The exit policy (this shadow exits 0 with the
/// document; the enforced fail-closed refusal stays in the default v1
/// path) is recorded for the separate producer-switch decision.
/// What the shadow v2 projector reads from the one evaluation, bundled
/// so the projector takes a single argument.
#[cfg(unix)]
struct ShadowV2<'a> {
    judged: &'a Judged,
    at: &'a CommitAt,
    contract_path: &'a Path,
    repository: &'a repo::Repository,
    verdict: crate::evaluate::Verdict,
    conflict: Option<String>,
    gaps: &'a [Gap],
    current: &'a [serde_json::Value],
    historical: &'a [serde_json::Value],
    listing: &'a runs::RunsOfTree,
}

#[cfg(unix)]
/// The private roots every emitted string is sanitized against, shared by
/// the projectors and the proof snapshot.
#[cfg(unix)]
fn sanitized_roots(repository: &repo::Repository) -> Vec<String> {
    crate::evaluate::private_roots(repository)
}

/// `sanitize` over given roots.
#[cfg(unix)]
fn sanitize_with(roots: &[String], text: &str) -> String {
    crate::evaluate::sanitize(text, roots)
}

/// The v2 projector's `safe` (review fix, second adversarial review L1):
/// sanitize, then reduce anything still reading as an absolute path to its
/// basename — a spelling of a root sanitize does not know (macOS /var
/// versus /private/var), or a path outside every root. Sentence messages
/// keep `sanitize`; the residual limitation there is recorded for the owner
/// register. Shared by the projectors and the proof snapshot, so no
/// identifier copied from raw evidence carries an absolute path into any
/// emitted document (X-6).
#[cfg(unix)]
fn safe_with(roots: &[String], text: &str) -> String {
    let sanitized = sanitize_with(roots, text);
    if sanitized.starts_with('/') {
        let trimmed = sanitized.trim_end_matches('/');
        if trimmed.is_empty() {
            "?".to_string()
        } else {
            trimmed.rsplit('/').next().unwrap_or(trimmed).to_string()
        }
    } else {
        sanitized
    }
}

fn project_v2(shadow: ShadowV2<'_>) -> serde_json::Value {
    let ShadowV2 {
        judged,
        at,
        contract_path,
        repository,
        verdict,
        conflict,
        gaps,
        current,
        historical,
        listing,
    } = shadow;
    use serde_json::json;
    let roots = sanitized_roots(repository);
    let sanitize = |text: &str| sanitize_with(&roots, text);
    let safe = |text: &str| safe_with(&roots, text);

    // The contract path, repo-relative or null; a relative CLI path is
    // resolved against the working directory first.
    let contract_absolute = if contract_path.is_absolute() {
        contract_path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(contract_path))
            .unwrap_or_else(|_| contract_path.to_path_buf())
    };

    // The ratified entry shape: safe identifiers only, `path`
    // repo-relative or null, the v1 `refusal` line carried as `message`.
    let project_entry = |entry: &serde_json::Value| {
        let receipt = entry["receipt"].as_str().unwrap_or("");
        let record = Path::new(receipt)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        json!({
            // `run` and `outcome` are copied from the raw receipt value;
            // sanitize them like every other emitted string (review fix:
            // a forged receipt must not smuggle a path into v2).
            "run": entry["run"].as_str().map(&safe),
            "record": record,
            "digest": entry["digest"],
            // Review fix (second adversarial review, L1): type-checked, not
            // copied — a forged receipt must not smuggle a path through a
            // number field; a non-integer projects as null.
            "started_at_ms": entry["started_at_ms"].as_u64(),
            "outcome": entry["outcome"].as_str().map(&safe),
            "judgement": entry["judgement"],
            "stage": entry["stage"],
            "recorded": entry["recorded"],
            // Review fix (second re-review, L1 follow-up): `retried` holds
            // raw journal task names — map each through `safe` like every
            // other copied identifier, so a path-named task with several
            // attempts cannot leak its absolute name.
            "retried": entry["retried"].as_array().map(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().map(&safe))
                    .collect::<Vec<_>>()
            }),
            "message": entry["refusal"].as_str().map(&sanitize),
            "path": crate::evaluate::repo_relative(Path::new(receipt), repository),
        })
    };

    let evidence_gaps: Vec<serde_json::Value> = gaps
        .iter()
        .map(|gap| {
            json!({
                "code": gap.code.v2_token(),
                "run": gap.run.as_deref().map(&safe),
                "record": gap.record,
                "path": gap.path,
                "scope": gap.scope.v2_token(),
                "affects_current": gap.affects_current,
                "message": sanitize(&gap.message),
            })
        })
        .collect();

    // The runs of the tree, sanitized: no receipt paths, only digests and
    // presence booleans. Review fix (second adversarial review, L1): every
    // string copied from the raw status document is sanitized like the
    // receipt-side strings — a forged journal (or a contract whose task
    // name is a path) must not smuggle an absolute path into v2.
    let runs: Vec<serde_json::Value> = listing
        .runs
        .iter()
        .map(|run_state| {
            let status = &run_state.status;
            json!({
                "run": status["run"].as_str().map(&safe),
                "state": status["state"].as_str().map(&safe),
                "outcome": status["outcome"].as_str().map(&safe),
                "started_at_ms": run_state.started_at_ms,
                "receipt": {
                    "digest": status["receipt"]["digest"].as_str().map(&safe),
                    "present": status["receipt"]["present"],
                    "kept_present": status["receipt"]["kept"]["present"],
                },
                "tasks": status["tasks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|task| {
                        json!({
                            "name": task["name"].as_str().map(&safe),
                            "state": task["state"].as_str().map(&safe),
                            "attempts": task["attempts"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|attempt| {
                                    attempt["outcome"]
                                        .as_str()
                                        .map(&safe)
                                        .unwrap_or_else(|| "running".to_string())
                                })
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>(),
            })
        })
        .collect();

    json!({
        "schema": "sykli-commit-status.v2",
        "commit": at.id,
        "tree": at.tree,
        "contract": {
            "path": crate::evaluate::repo_relative(&contract_absolute, repository),
            "hash": judged.hash,
        },
        "verdict": verdict.v2_token(),
        "conflict": conflict.map(|message| sanitize(&message)),
        "evidence_gaps": evidence_gaps,
        "current": current.iter().map(&project_entry).collect::<Vec<_>>(),
        "historical": historical.iter().map(&project_entry).collect::<Vec<_>>(),
        "runs": runs,
        "trust": TRUST,
    })
}

/// `status --commit` for a person.
#[cfg(unix)]
pub(super) fn describe_commit(status: &serde_json::Value) -> String {
    let short = |value: &serde_json::Value| {
        value
            .as_str()
            .map(|text| text.chars().take(12).collect::<String>())
            .unwrap_or_else(|| "?".into())
    };
    let mut lines = vec![format!(
        "commit {} (tree {}): {}",
        short(&status["commit"]),
        short(&status["tree"]),
        status["verdict"].as_str().unwrap_or("?")
    )];
    for (title, key) in [
        ("current", "current"),
        ("historical, not current", "historical"),
    ] {
        let entries = status[key].as_array().cloned().unwrap_or_default();
        if entries.is_empty() {
            continue;
        }
        lines.push(format!("{title}:"));
        for entry in entries {
            // Both projectors' entry shapes: v1 names `receipt`/`refusal`,
            // the shadow v2 names `path` (or `record`)/`message` (review
            // fix: the human surface degraded to "?" under the opt-in).
            let name = entry["receipt"]
                .as_str()
                .or_else(|| entry["path"].as_str())
                .or_else(|| entry["record"].as_str())
                .unwrap_or("?");
            let refusal = entry["refusal"]
                .as_str()
                .or_else(|| entry["message"].as_str());
            lines.push(format!(
                "  {} {} ({}){}",
                entry["judgement"].as_str().unwrap_or("?"),
                name,
                entry["outcome"].as_str().unwrap_or("?"),
                refusal
                    .map(|refusal| format!(": {refusal}"))
                    .unwrap_or_default()
            ));
        }
    }
    // The shadow v2 document carries structured gaps the v1 shape cannot;
    // show them so the human surface sees what the JSON shows.
    for gap in status["evidence_gaps"].as_array().into_iter().flatten() {
        lines.push(format!(
            "gap {} ({}, affects_current={}){}: {}",
            gap["code"].as_str().unwrap_or("?"),
            gap["scope"].as_str().unwrap_or("?"),
            gap["affects_current"].as_bool().unwrap_or(false),
            gap["run"]
                .as_str()
                .map(|run| format!(" run {}", &run[..run.len().min(12)]))
                .unwrap_or_default(),
            gap["message"].as_str().unwrap_or("?")
        ));
    }
    for run in status["runs"].as_array().into_iter().flatten() {
        lines.push(format!(
            "run {}: {}",
            short(&run["run"]),
            run["state"].as_str().unwrap_or("?")
        ));
    }
    lines.join("\n")
}

/// `sykli status` with neither `--run` nor `--commit`: what is cooking
/// (`sykli-branch-status.v1`). One entry per local branch: its commit; its
/// proof, the verdict `status --commit` gives for it by the contract the
/// commit carries; the review kept for its tree, against origin's default
/// branch as this clone last fetched it; and how far it is ahead of and
/// behind that branch. It reads this clone's refs, notes, receipts and runs,
/// and nothing else. Branch facts are read in a fixed number of Git calls
/// however many branches there are: `for-each-ref` for the branches and again
/// for how far each is from the base, `notes list` for the reviews, and one
/// `cat-file --batch` for every commit, its contract and inputs, and every
/// review. Resolving a kept review's earlier round chain can additionally ask
/// Git for each earlier head and its note.
///
/// The review token a kept review reads, agreeing with the pre-push hook.
/// `passing` is whether the review's own verdict passes (`exit_code == 0`,
/// which covers `fine`, `look` and an overruled blocking review); `state` is
/// its level token or `overruled`; `chain` is the earlier-findings check. The
/// hook refuses a passing review whose earlier findings are unpinned *or*
/// whose chain cannot be read — `ensure_passable` propagates that error — so
/// status must not read `fine`/`look` either: both read `unpinned`. (Before,
/// an unreadable chain still read `fine`/`look` while the hook refused the
/// same review.) A blocking review reads `blocking` regardless of the chain.
fn review_token(
    passing: bool,
    state: &str,
    chain: &Result<Vec<review::Unresolved>, String>,
) -> String {
    let refused = match chain {
        Ok(missing) => passing && !missing.is_empty(),
        Err(_) => passing,
    };
    if refused {
        "unpinned".to_string()
    } else {
        state.to_string()
    }
}

#[cfg(unix)]
pub(super) fn branch_status(against: Option<&str>) -> Result<serde_json::Value, String> {
    use serde_json::json;
    const REMOTE: &str = "origin";
    let repository = repo::repository().map_err(|_| "not inside a git repository".to_string())?;
    // Contracts and receipts are looked for from the top level.
    std::env::set_current_dir(&repository.root)
        .map_err(|error| format!("cannot enter {}: {error}", repository.root.display()))?;
    let contract = resolve_contract(PathBuf::from("sykli.rs"));
    let mut warnings = Vec::new();

    // Every local branch, and every branch of the remote this clone has.
    let listed = git(&[
        "for-each-ref",
        "--format=%(refname)%00%(objectname)%00%(tree)%00%(HEAD)",
        "refs/heads/",
        &format!("refs/remotes/{REMOTE}/"),
    ])?;
    struct Branch {
        name: String,
        commit: String,
        tree: String,
        current: bool,
    }
    let mut branches = Vec::new();
    let mut remote_branches = HashMap::new();
    for line in listed.lines() {
        let [refname, commit, tree, head] = line.split('\0').collect::<Vec<_>>()[..] else {
            return Err(format!("unexpected line from git for-each-ref: {line:?}"));
        };
        match refname.strip_prefix("refs/heads/") {
            Some(name) => branches.push(Branch {
                name: name.to_string(),
                commit: commit.to_string(),
                tree: tree.to_string(),
                current: head == "*",
            }),
            None => {
                remote_branches.insert(refname.to_string(), commit.to_string());
            }
        }
    }

    // The base, as the pre-push hook and `review` find the default branch:
    // what refs/remotes/origin/HEAD names, else main or master, whichever
    // this clone has.
    let tracking = |branch: &str| format!("refs/remotes/{REMOTE}/{branch}");
    let target = hook::remote_head(repository, REMOTE);
    let exists = target
        .as_deref()
        .is_some_and(|target| remote_branches.contains_key(target));
    let candidates = if let Some(name) = against {
        if !repo::branch_name(name) || !remote_branches.contains_key(&tracking(name)) {
            return Err(format!("unknown branch {REMOTE}/{name}"));
        }
        vec![format!("refs/heads/{name}")]
    } else {
        hook::default_branches(Some(REMOTE), target.as_deref(), exists).0
    };
    let present = candidates
        .iter()
        .filter_map(|name| name.strip_prefix("refs/heads/"))
        .filter(|branch| remote_branches.contains_key(&tracking(branch)))
        .collect::<Vec<_>>();
    let base = match present[..] {
        [branch] => Some((
            branch.to_string(),
            remote_branches[&tracking(branch)].clone(),
        )),
        _ => {
            warnings.push(format!(
                "{REMOTE}'s default branch is unknown here, so the reviews and how far each \
                 branch is from it are unknown: name it with `git remote set-head {REMOTE} --auto`"
            ));
            None
        }
    };

    let mut distance = HashMap::new();
    let mut notes = None;
    if let Some((branch, _)) = &base {
        if !branches.is_empty() {
            match git(&[
                "for-each-ref",
                &format!("--format=%(refname)%00%(ahead-behind:{})", tracking(branch)),
                "refs/heads/",
            ]) {
                Ok(listed) => {
                    for line in listed.lines() {
                        let counted = line.split_once('\0').and_then(|(refname, counts)| {
                            let (ahead, behind) = counts.split_once(' ')?;
                            Some((
                                refname.strip_prefix("refs/heads/")?.to_string(),
                                (ahead.parse::<u64>().ok()?, behind.parse::<u64>().ok()?),
                            ))
                        });
                        distance.extend(counted);
                    }
                }
                Err(error) => warnings.push(format!(
                    "how far each branch is from {REMOTE}/{branch} is unknown (git 2.41 or \
                     later counts it): {error}"
                )),
            }
        }
        match git(&["notes", "--ref", review::NOTES, "list"]) {
            Ok(listed) => {
                notes = Some(
                    listed
                        .lines()
                        .filter_map(|line| line.split_once(' '))
                        .map(|(blob, object)| (object.to_string(), blob.to_string()))
                        .collect::<HashMap<_, _>>(),
                );
            }
            Err(error) => warnings.push(format!("the reviews could not be listed: {error}")),
        }
    }

    // One session: every branch's commit, contract and inputs, then every
    // review note a branch's tree has.
    let mut revs = branches
        .iter()
        .map(|branch| branch.commit.clone())
        .collect::<Vec<_>>();
    revs.sort();
    revs.dedup();
    let mut session = repository.session(Vec::new());
    // The base's landing workflow, which each branch is judged against, as
    // the pre-push hook judges a push against the tip it replaces.
    // Read as the hook reads a tip: the root contract the base commit
    // carries (sykli.json, else sykli.rs, which cannot be read), whatever
    // the checkout holds.
    let base_land = match &base {
        Some((_, commit)) => {
            let names = hook::ROOT_CONTRACTS.map(|name| format!("{commit}:{name}"));
            let answers = ask_in(&mut session, names.to_vec())?;
            Some(match hook::contract_in(&answers, commit) {
                None => Ok(None),
                Some(path) => {
                    ContractNames::new(commit, &path).and_then(|names| names.land(&answers))
                }
            })
        }
        None => None,
    };
    let facts = commits_facts(&mut session, &revs, &contract)?;
    // Approvals are listed only where some contract declares a landing
    // workflow: without one, nothing waits for a person.
    let declared = matches!(base_land, Some(Ok(Some(_)) | Err(_)))
        || facts.iter().any(|fact| {
            fact.as_ref()
                .is_ok_and(|(judged, _)| judged.contract.land.is_some())
        });
    let mut approvals = None;
    if declared && base.is_some() {
        match git(&["notes", "--ref", land::NOTES, "list"]) {
            Ok(listed) => {
                approvals = Some(
                    listed
                        .lines()
                        .filter_map(|line| line.split_once(' '))
                        .map(|(blob, object)| (object.to_string(), blob.to_string()))
                        .collect::<HashMap<_, _>>(),
                );
            }
            Err(error) => warnings.push(format!("the approvals could not be listed: {error}")),
        }
    }
    let mut blobs = branches
        .iter()
        .filter_map(|branch| notes.as_ref()?.get(&branch.tree).cloned())
        .collect::<Vec<_>>();
    blobs.extend(
        branches
            .iter()
            .filter_map(|branch| approvals.as_ref()?.get(&branch.tree).cloned()),
    );
    let reviews = ask_in(&mut session, blobs)?;
    session.finish()?;
    let fact_of = revs
        .iter()
        .map(String::as_str)
        .zip(&facts)
        .collect::<HashMap<_, _>>();
    // The paths each branch changes, in one `git diff-tree`, for the
    // branches some `land.person` pattern could judge.
    let mut changed = HashMap::new();
    if let (Some((_, tip)), Some(base_land)) = (&base, &base_land) {
        let base_person = base_land
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .is_some_and(|land| !land.person.is_empty());
        let mut asked = branches
            .iter()
            .filter(|branch| {
                distance
                    .get(&branch.name)
                    .is_none_or(|(ahead, _)| *ahead > 0)
            })
            .filter(|branch| {
                base_person
                    || fact_of[branch.commit.as_str()]
                        .as_ref()
                        .is_ok_and(|(judged, _)| {
                            judged
                                .contract
                                .land
                                .as_ref()
                                .is_some_and(|land| !land.person.is_empty())
                        })
            })
            .map(|branch| branch.commit.clone())
            .collect::<Vec<_>>();
        asked.sort();
        asked.dedup();
        if !asked.is_empty() {
            match land::changed_from(&repository.root, tip, &asked) {
                Ok(found) => changed = found,
                Err(error) => warnings.push(format!(
                    "the paths each branch changes are unknown, so what waits for a person is \
                     too: {error}"
                )),
            }
        }
    }

    let (kept_paths, gaps) = kept_receipt_paths(repository);
    let forbidden = review::Forbidden::of(repository);
    let proofs = revs
        .iter()
        .zip(&facts)
        .map(|(rev, fact)| {
            let verdict = fact
                .as_ref()
                .map_err(String::clone)
                .and_then(|(judged, at)| {
                    status_of(
                        judged,
                        at,
                        &contract,
                        &kept_paths,
                        repository,
                        Shadow::default(),
                        gaps.clone(),
                    )
                    .map(|status| status["verdict"].as_str().unwrap_or("unknown").to_string())
                });
            (rev.as_str(), verdict)
        })
        .collect::<HashMap<_, _>>();

    let mut entries = Vec::new();
    for branch in &branches {
        let proof = match &proofs[branch.commit.as_str()] {
            Ok(verdict) if verdict == "passed" => "proven".to_string(),
            Ok(verdict) => verdict.clone(),
            Err(why) => {
                warnings.push(format!("{}: the proof is unknown: {why}", branch.name));
                "unknown".to_string()
            }
        };
        let (ahead, behind) = distance
            .get(&branch.name)
            .map_or((None, None), |(ahead, behind)| {
                (Some(*ahead), Some(*behind))
            });
        // The reviewer's evidence, wherever a review is kept for the tree,
        // and every earlier blocking finding still without a pin or overrule.
        let mut reviewer = serde_json::Value::Null;
        let mut unresolved = serde_json::Value::Null;
        let review = match (&base, &notes) {
            (Some(_), Some(_)) if ahead == Some(0) => Some("-".to_string()),
            (Some((_, tip)), Some(notes)) => Some(match notes.get(&branch.tree) {
                None => "none".to_string(),
                Some(blob) => {
                    let read = answer(&reviews, blob)
                        .ok_or_else(|| format!("its note {blob} cannot be read"))
                        .and_then(|note| review::record_of(&note.bytes, &branch.tree));
                    if let Ok(record) = &read {
                        let program = record.reviewer_program.as_ref();
                        reviewer = json!({
                            "agent": record.reviewer,
                            "path": program.map(|program| &program.path),
                            "sha256": program.map(|program| &program.sha256),
                            "interpreter": program.and_then(|program| program.interpreter.as_ref()),
                        });
                    }
                    match read {
                        Err(why) => {
                            warnings.push(format!(
                                "{}: the review kept for its tree: {why}",
                                branch.name
                            ));
                            "unreadable".to_string()
                        }
                        // A review answers only for the tip it was read
                        // against.
                        Ok(record) if record.base != *tip => "stale".to_string(),
                        // And only with its reviewer's evidence, as the
                        // pre-push hook judges it.
                        Ok(record) if review::unproven(&record, &forbidden).is_some() => {
                            if let Some(why) = review::unproven(&record, &forbidden) {
                                warnings.push(format!(
                                    "{}: the review kept for its tree {why}: the pre-push hook \
                                     refuses it; run `sykli review` with it checked out",
                                    branch.name
                                ));
                            }
                            "no-evidence".to_string()
                        }
                        Ok(record) => {
                            let state = if record.overruled.is_some() {
                                "overruled".to_string()
                            } else {
                                record.level.to_string()
                            };
                            let passing = review::exit_code(&record) == 0;
                            let chain =
                                review::unresolved_findings(&repository.root, &record, &forbidden);
                            match &chain {
                                Ok(missing) => {
                                    unresolved = json!(missing);
                                }
                                Err(why) => {
                                    warnings.push(format!(
                                        "{}: the earlier blocking findings are unknown: {why}",
                                        branch.name
                                    ));
                                }
                            }
                            review_token(passing, &state, &chain)
                        }
                    }
                }
            }),
            _ => None,
        };
        // The landing workflow the branch's commit declares, and where it
        // stands against the base.
        let landing = match fact_of[branch.commit.as_str()] {
            Err(_) => serde_json::Value::Null,
            Ok((judged, _)) => {
                let declared = judged.contract.land.clone().unwrap_or_default();
                let (needs, approval, approved_by) = match (
                    &base,
                    &base_land,
                    land::standing(ahead, behind),
                ) {
                    (_, _, land::Standing::Nothing) => (json!(null), json!("-"), json!(null)),
                    // The hook asks a branch behind the base to merge it in
                    // first; nothing else is claimed for it until then, nor
                    // where git cannot count how far it is.
                    (Some(_), Some(_), land::Standing::Behind) => {
                        (json!(null), json!("behind"), json!(null))
                    }
                    (Some(_), Some(_), land::Standing::Unknown) => {
                        (json!(null), json!("unknown"), json!(null))
                    }
                    (Some((_, tip)), Some(base_land), land::Standing::Judged) => {
                        let against = match base_land {
                            Ok(land) => land::Base::Declared(land.as_ref()),
                            Err(_) => land::Base::Unknown,
                        };
                        let needs = land::needs(judged.contract.land.as_ref(), against, || {
                            changed
                                .get(&branch.commit)
                                .cloned()
                                .ok_or_else(|| "the paths it changes were not listed".to_string())
                        });
                        match needs {
                            Err(why) => {
                                warnings.push(format!(
                                    "{}: what it needs to land is unknown: {why}",
                                    branch.name
                                ));
                                (json!(null), json!(null), json!(null))
                            }
                            Ok(needs) => {
                                let (approval, by) = match (&needs.person, &approvals) {
                                    (None, _) => ("not-needed", None),
                                    (Some(_), None) => ("unknown", None),
                                    (Some(_), Some(approvals)) => {
                                        let note = approvals.get(&branch.tree).map(|blob| {
                                            answer(&reviews, blob)
                                                .map(|note| note.bytes.clone())
                                                .unwrap_or_default()
                                        });
                                        match land::kept(note.as_deref(), &branch.tree, tip) {
                                            land::Kept::None => ("needed", None),
                                            land::Kept::Approved(approval) => {
                                                ("approved", Some(approval.by))
                                            }
                                            land::Kept::Elsewhere(_) => ("stale", None),
                                            land::Kept::Unreadable(why) => {
                                                warnings.push(format!(
                                                    "{}: the approval kept for its tree: {why}",
                                                    branch.name
                                                ));
                                                ("unreadable", None)
                                            }
                                        }
                                    }
                                };
                                let waits = needs.person.clone();
                                (
                                    json!({
                                        "review": needs.review,
                                        "person": waits.is_some(),
                                        "touched": waits.as_ref().map_or(Vec::new(), |waits| waits.paths.clone()),
                                        "changes_land": waits.is_some_and(|waits| waits.workflow),
                                    }),
                                    json!(approval),
                                    json!(by),
                                )
                            }
                        }
                    }
                    _ => (json!(null), json!(null), json!(null)),
                };
                json!({
                    "review": declared.review,
                    "person": declared.person,
                    "needs": needs,
                    "approval": approval,
                    "approved_by": approved_by,
                })
            }
        };
        entries.push(json!({
            "branch": branch.name,
            "current": branch.current,
            "commit": branch.commit,
            "tree": branch.tree,
            "proof": proof,
            "review": review,
            "reviewer": reviewer,
            "unresolved": unresolved,
            "ahead": ahead,
            "behind": behind,
            "land": landing,
        }));
    }
    Ok(json!({
        "schema": "sykli-branch-status.v1",
        "remote": REMOTE,
        "base": base.map(|(branch, commit)| json!({"branch": branch, "commit": commit})),
        "branches": entries,
        "warnings": warnings,
    }))
}

/// `sykli status` for a person: what it is against, then one line per
/// branch, the one checked out marked `*`.
#[cfg(unix)]
pub(super) fn describe_branches(status: &serde_json::Value) -> String {
    let short = |value: &serde_json::Value| {
        value
            .as_str()
            .map(|text| text.chars().take(12).collect::<String>())
            .unwrap_or_else(|| "?".into())
    };
    let remote = status["remote"].as_str().unwrap_or("?");
    let mut text = match status["base"]["branch"].as_str() {
        Some(branch) => format!(
            "against {remote}/{branch} at {}, as this clone last fetched it\n",
            short(&status["base"]["commit"])
        ),
        None => format!("against nothing: {remote}'s default branch is unknown here\n"),
    };
    let branches = status["branches"].as_array().cloned().unwrap_or_default();
    let width = branches
        .iter()
        .map(|branch| {
            branch["branch"]
                .as_str()
                .map_or(1, |name| name.chars().count())
        })
        .max()
        .unwrap_or(0);
    for branch in &branches {
        let count = |key: &str| {
            branch[key]
                .as_u64()
                .map_or_else(|| "?".to_string(), |count| count.to_string())
        };
        let reviewer = &branch["reviewer"];
        let interpreter = match reviewer["interpreter"]["path"].as_str() {
            Some(path) => format!(
                "; interpreter {path}, sha256 {}",
                reviewer["interpreter"]["sha256"].as_str().unwrap_or("?")
            ),
            None => String::new(),
        };
        let by = match (reviewer["agent"].as_str(), reviewer["path"].as_str()) {
            (Some(agent), Some(path)) => format!(
                "  by {agent} ({path}, sha256 {}{interpreter})",
                reviewer["sha256"].as_str().unwrap_or("?")
            ),
            (Some(agent), None) => format!("  by {agent} (no reviewer evidence recorded)"),
            _ => String::new(),
        };
        let land = &branch["land"];
        // A review the landing workflow does not ask for is not shown.
        let review = if land["needs"]["review"] == false {
            "off"
        } else {
            branch["review"].as_str().unwrap_or("unknown")
        };
        let person = land["approval"].as_str().unwrap_or("unknown");
        let mut waits = land["needs"]["touched"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|path| path.as_str().map(String::from))
            .collect::<Vec<_>>();
        if land["needs"]["changes_land"] == true {
            waits.push("land itself".to_string());
        }
        let waits = if matches!(person, "needed" | "stale" | "unreadable") && !waits.is_empty() {
            const SHOWN: usize = 5;
            let more = waits.len().saturating_sub(SHOWN);
            waits.truncate(SHOWN);
            if more > 0 {
                waits.push(format!("and {more} more"));
            }
            format!("  waits for a person: {}", waits.join(", "))
        } else {
            String::new()
        };
        text.push_str(&format!(
            "{} {:width$}  {}  {:<8}  review {:<10}  person {:<10}  {} ahead  {} behind{waits}{by}\n",
            if branch["current"] == true { "*" } else { " " },
            branch["branch"].as_str().unwrap_or("?"),
            short(&branch["commit"]),
            branch["proof"].as_str().unwrap_or("?"),
            review,
            person,
            count("ahead"),
            count("behind"),
        ));
        for finding in branch["unresolved"].as_array().into_iter().flatten() {
            let head = short(&finding["head"]);
            let target = match finding["finding"].as_u64() {
                Some(index) => format!("finding {index}"),
                None => "verdict".to_string(),
            };
            text.push_str(&format!(
                "    unresolved {head} {target}: {}\n",
                finding["text"].as_str().unwrap_or("?")
            ));
        }
    }
    if branches.is_empty() {
        text.push_str("no local branch\n");
    }
    text
}

/// The purity pins for the S-5 split (CL-02-S, sykli#168): `evaluate` runs
/// over a frozen `Capture` — every read pre-filled, any cache miss answered
/// with Err instead of a file-system read — so these tests pin not just the
/// output but the exact read set the pure core relies on. A receipt the
/// tree filter or the digest dedup excludes is never judged (no judge entry
/// is provided for it, so judging it would surface as `unverifiable`); a run
/// a receipt names must be in the `known` cache or the evaluation aborts.
#[cfg(test)]
mod purity_tests {
    use super::{Capture, Kept, Shadow, evaluate};
    use crate::evaluate::{Gap, GapCode, Scope};
    use crate::{Check, CommitAt, Judged, NOT_VERIFIABLE, repo, runs};
    use serde_json::{Value, json};
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use sykli::{CONTRACT_SCHEMA, Contract, Task, sha256};

    const TREE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER_TREE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const CONTRACT_HASH: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const OTHER_CONTRACT: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

    fn task(name: &str) -> Task {
        Task {
            name: name.to_owned(),
            run: "true".to_owned(),
            workdir: None,
            env: BTreeMap::new(),
            after: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            runtime: None,
            inherit: Vec::new(),
            contract_inputs: Vec::new(),
            reuse: true,
        }
    }

    fn judged() -> Judged {
        Judged {
            contract: Contract {
                schema: CONTRACT_SCHEMA.to_owned(),
                tasks: vec![task("build")],
                land: None,
            },
            hash: CONTRACT_HASH.to_owned(),
            lock: None,
            lock_digest: None,
            outside: None,
            contract_inputs: None,
        }
    }

    fn at() -> CommitAt {
        CommitAt {
            id: "e".repeat(40),
            tree: TREE.to_owned(),
            inputs: None,
        }
    }

    fn repository() -> repo::Repository {
        repo::Repository::at(PathBuf::from("/repo"), PathBuf::from("/repo/.git"))
    }

    /// A kept receipt naming `tree`, with `run` and its claim time. `name`
    /// is also recorded inside the receipt so two differently-named receipts
    /// have distinct digests. The path is synthetic and does not exist: a
    /// frozen `spelled` answers it unchanged, which is also what the real
    /// `spelled` does for a path that does not resolve.
    fn kept(name: &str, tree: &str, run: Option<&str>, started_at_ms: u64, outcome: &str) -> Kept {
        let receipt = json!({
            "subject": {"tree_oid": tree},
            "run": run,
            "started_at_ms": started_at_ms,
            "outcome": outcome,
            "marker": name,
        });
        let bytes = serde_json::to_vec(&receipt).unwrap();
        Kept {
            path: PathBuf::from(format!("/repo/.sykli/receipts/{name}.json")),
            bytes,
            receipt,
        }
    }

    fn digest(k: &Kept) -> String {
        sha256(&k.bytes)
    }

    fn check(name: &'static str, ok: bool, failure_code: u8) -> Check {
        Check {
            name,
            expected: "expected".to_owned(),
            actual: "actual".to_owned(),
            ok,
            failure_code,
        }
    }

    /// A run's status as the walk and the not_judged classification read it.
    fn run_state(
        run: &str,
        started_at_ms: u64,
        state: &str,
        receipt_digest: &str,
        journal_readable: bool,
        contract_hash: &str,
    ) -> runs::RunState {
        runs::RunState {
            status: json!({
                "run": run,
                "state": state,
                "outcome": "passed",
                "receipt": {
                    "digest": receipt_digest,
                    "path": format!("/repo/.sykli/receipts/{run}.json"),
                    "kept": {"path": Value::Null},
                },
                "tasks": [],
                "subject": {"dirty": false},
            }),
            journal_readable,
            started_at_ms,
            contract_hash: contract_hash.to_owned(),
        }
    }

    /// A kept run's journal that concluded with the receipt digest `digest`.
    fn known_completed(digest: &str) -> runs::Known {
        runs::Known::Kept(Ok(json!({
            "state": "completed",
            "receipt": {"digest": digest},
            "tasks": [],
        })))
    }

    /// Run the pure `evaluate` over a frozen capture of the given reads.
    /// `judge` is keyed by the receipt's (synthetic, unresolvable) path.
    fn eval(
        kept: Vec<Kept>,
        runs: Vec<runs::RunState>,
        read_ok: HashSet<String>,
        known: HashMap<String, Result<runs::Known, String>>,
        judge: HashMap<PathBuf, Result<Vec<Check>, String>>,
    ) -> Result<Value, String> {
        let judged = judged();
        let at = at();
        let repository = repository();
        let capture = Capture::frozen(
            runs::RunsOfTree {
                runs,
                gaps: Vec::new(),
            },
            kept,
            read_ok,
            Vec::new(),
            known,
            judge,
        );
        evaluate(
            &judged,
            &at,
            Path::new("sykli.json"),
            &repository,
            Shadow::default(),
            Vec::new(),
            &capture,
        )
    }

    #[test]
    fn the_tree_filter_excludes_another_trees_receipt_before_judging() {
        // No judge entry is provided for the other tree's receipt: were it
        // judged, the frozen miss would surface it as `unverifiable`.
        let mine = kept("mine", TREE, None, 1, "passed");
        let other = kept("other", OTHER_TREE, None, 2, "passed");
        let judge = HashMap::from([(mine.path.clone(), Ok(vec![]))]);
        let doc = eval(
            vec![mine, other],
            vec![],
            HashSet::new(),
            HashMap::new(),
            judge,
        )
        .unwrap();
        let current = doc["current"].as_array().unwrap();
        assert_eq!(current.len(), 1, "{doc}");
        assert_eq!(current[0]["receipt"], "/repo/.sykli/receipts/mine.json");
        assert_eq!(current[0]["judgement"], "verified");
        assert!(
            doc["historical"].as_array().unwrap().is_empty(),
            "the other tree's receipt is filtered before judging: {doc}"
        );
    }

    #[test]
    fn the_digest_dedup_judges_a_repeated_receipt_only_once() {
        // Same content, two paths: one digest, so the second is skipped
        // before judging (no judge entry is provided for it).
        let receipt = json!({
            "subject": {"tree_oid": TREE},
            "run": Value::Null,
            "started_at_ms": 1,
            "outcome": "passed",
            "marker": "same",
        });
        let bytes = serde_json::to_vec(&receipt).unwrap();
        let a = Kept {
            path: PathBuf::from("/repo/.sykli/receipts/a.json"),
            bytes: bytes.clone(),
            receipt: receipt.clone(),
        };
        let b = Kept {
            path: PathBuf::from("/repo/.sykli/receipts/b.json"),
            bytes,
            receipt,
        };
        assert_eq!(digest(&a), digest(&b), "same content, same digest");
        let judge = HashMap::from([(a.path.clone(), Ok(vec![]))]);
        let doc = eval(vec![a, b], vec![], HashSet::new(), HashMap::new(), judge).unwrap();
        assert_eq!(doc["current"].as_array().unwrap().len(), 1, "{doc}");
        assert_eq!(doc["current"][0]["receipt"], "/repo/.sykli/receipts/a.json");
        assert!(doc["historical"].as_array().unwrap().is_empty(), "{doc}");
    }

    #[test]
    fn the_first_failing_check_maps_to_its_judgement() {
        // verified: no failing check. partial: "selection". failed:
        // "outcome". unverifiable: the NOT_VERIFIABLE failure code, or a
        // judge Err. not-applicable: any other failing check. verified,
        // partial and failed are current; the rest historical.
        type Case = (&'static str, Result<Vec<Check>, String>, &'static str, bool);
        let cases: Vec<Case> = vec![
            (
                "verified",
                Ok(vec![check("outcome", true, 0)]),
                "verified",
                true,
            ),
            (
                "partial",
                Ok(vec![check("selection", false, 1)]),
                "partial",
                true,
            ),
            (
                "failed",
                Ok(vec![check("outcome", false, 1)]),
                "failed",
                true,
            ),
            (
                "unverifiable-code",
                Ok(vec![check("inputs", false, NOT_VERIFIABLE)]),
                "unverifiable",
                false,
            ),
            (
                "not-applicable",
                Ok(vec![check("inputs", false, 3)]),
                "not-applicable",
                false,
            ),
            (
                "unverifiable-err",
                Err("receipt unreadable".to_owned()),
                "unverifiable",
                false,
            ),
        ];
        let mut kept_all = Vec::new();
        let mut judge_all = HashMap::new();
        for (name, checks, _, _) in &cases {
            let k = kept(name, TREE, None, 1, "passed");
            judge_all.insert(k.path.clone(), checks.clone());
            kept_all.push(k);
        }
        let doc = eval(kept_all, vec![], HashSet::new(), HashMap::new(), judge_all).unwrap();
        for (name, _, judgement, is_current) in &cases {
            let wanted = format!("/repo/.sykli/receipts/{name}.json");
            let entry = doc["current"]
                .as_array()
                .unwrap()
                .iter()
                .chain(doc["historical"].as_array().unwrap().iter())
                .find(|entry| entry["receipt"] == wanted)
                .unwrap_or_else(|| panic!("no entry for {name}: {doc}"));
            assert_eq!(
                entry["judgement"].as_str().unwrap(),
                *judgement,
                "{name}: {doc}"
            );
            let in_current = doc["current"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["receipt"] == wanted);
            assert_eq!(in_current, *is_current, "{name} current/historical: {doc}");
        }
    }

    #[test]
    fn an_unconcluded_run_is_not_judged_and_not_recorded() {
        // The run has not concluded with the receipt: `unconcluded`,
        // historical, not recorded — and judge is never called (no judge
        // entry is provided, so calling it would surface as `unverifiable`).
        let k = kept("rcpt", TREE, Some("run1"), 1, "passed");
        let known = HashMap::from([(
            "run1".to_owned(),
            Ok(runs::Known::Kept(Ok(json!({
                "state": "running",
                "receipt": {"digest": digest(&k)},
                "tasks": [],
            })))),
        )]);
        let doc = eval(vec![k], vec![], HashSet::new(), known, HashMap::new()).unwrap();
        let historical = doc["historical"].as_array().unwrap();
        assert_eq!(historical.len(), 1, "{doc}");
        assert_eq!(historical[0]["judgement"], "unconcluded");
        assert_eq!(historical[0]["recorded"], false);
        assert!(doc["current"].as_array().unwrap().is_empty(), "{doc}");
    }

    #[test]
    fn a_run_that_concluded_with_another_receipt_is_unrecorded() {
        let k = kept("rcpt", TREE, Some("run1"), 1, "passed");
        let known = HashMap::from([("run1".to_owned(), Ok(known_completed(&"f".repeat(64))))]);
        let doc = eval(vec![k], vec![], HashSet::new(), known, HashMap::new()).unwrap();
        let historical = doc["historical"].as_array().unwrap();
        assert_eq!(historical.len(), 1, "{doc}");
        assert_eq!(historical[0]["judgement"], "unrecorded");
        assert_eq!(historical[0]["recorded"], false);
    }

    #[test]
    fn a_run_that_concluded_with_the_receipt_is_recorded_and_judged() {
        let k = kept("rcpt", TREE, Some("run1"), 1, "passed");
        let known = HashMap::from([("run1".to_owned(), Ok(known_completed(&digest(&k))))]);
        let judge = HashMap::from([(k.path.clone(), Ok(vec![]))]);
        let doc = eval(vec![k], vec![], HashSet::new(), known, judge).unwrap();
        let current = doc["current"].as_array().unwrap();
        assert_eq!(current.len(), 1, "{doc}");
        assert_eq!(current[0]["judgement"], "verified");
        assert_eq!(current[0]["recorded"], true);
    }

    #[test]
    fn a_pruned_run_is_recorded_only_when_its_tombstone_names_the_receipt() {
        // Pruned, tombstone names this receipt: recorded, judged.
        let k = kept("rcpt", TREE, Some("run1"), 1, "passed");
        let note = json!({"state": "completed", "receipt": {"digest": digest(&k)}});
        let known = HashMap::from([("run1".to_owned(), Ok(runs::Known::Pruned(note)))]);
        let judge = HashMap::from([(k.path.clone(), Ok(vec![]))]);
        let doc = eval(vec![k], vec![], HashSet::new(), known, judge).unwrap();
        assert_eq!(doc["current"][0]["recorded"], true, "{doc}");
        assert_eq!(doc["current"][0]["judgement"], "verified", "{doc}");

        // Pruned without concluding with it: unconcluded, not recorded.
        let k2 = kept("rcpt2", TREE, Some("run2"), 1, "passed");
        let note2 = json!({"state": "failed", "receipt": {"digest": "f".repeat(64)}});
        let known2 = HashMap::from([("run2".to_owned(), Ok(runs::Known::Pruned(note2)))]);
        let doc2 = eval(vec![k2], vec![], HashSet::new(), known2, HashMap::new()).unwrap();
        assert_eq!(doc2["historical"][0]["judgement"], "unconcluded", "{doc2}");
        assert_eq!(doc2["historical"][0]["recorded"], false, "{doc2}");
    }

    #[test]
    fn a_receipt_naming_an_unknown_run_is_judged_but_not_recorded() {
        let k = kept("rcpt", TREE, Some("run1"), 1, "passed");
        let known = HashMap::from([("run1".to_owned(), Ok(runs::Known::Unknown))]);
        let judge = HashMap::from([(k.path.clone(), Ok(vec![]))]);
        let doc = eval(vec![k], vec![], HashSet::new(), known, judge).unwrap();
        assert_eq!(doc["current"][0]["judgement"], "verified", "{doc}");
        assert_eq!(doc["current"][0]["recorded"], false, "{doc}");
    }

    #[test]
    fn a_newer_complete_run_supersedes_an_older_runs_gap() {
        // A complete readable run (concluded, journal read, its receipt
        // digest read and judged full-coverage) supersedes the gaps of every
        // run it is strictly newer than: the older run's unreadable journal
        // is historical, so the v1 document is emitted, not refused.
        let complete = kept("complete", TREE, None, 10, "passed");
        let complete_digest = digest(&complete);
        let judge = HashMap::from([(complete.path.clone(), Ok(vec![]))]); // verified -> full_proof
        let runs = vec![
            run_state(
                "newcomplete",
                10,
                "completed",
                &complete_digest,
                true,
                CONTRACT_HASH,
            ),
            run_state(
                "oldgapped",
                5,
                "completed",
                &"f".repeat(64),
                false,
                CONTRACT_HASH,
            ),
        ];
        let read_ok = HashSet::from([complete_digest.clone()]);
        let doc = eval(vec![complete], runs, read_ok, HashMap::new(), judge).unwrap();
        assert_eq!(doc["verdict"], "passed", "{doc}");
    }

    #[test]
    fn a_gap_wins_a_started_at_ms_tie_against_a_complete_run() {
        // Same start time: the gap is current-affecting (a gap wins a tie),
        // so the v1 document refuses.
        let complete = kept("complete", TREE, None, 5, "passed");
        let complete_digest = digest(&complete);
        let judge = HashMap::from([(complete.path.clone(), Ok(vec![]))]);
        let runs = vec![
            run_state(
                "complete",
                5,
                "completed",
                &complete_digest,
                true,
                CONTRACT_HASH,
            ),
            run_state(
                "gapped",
                5,
                "completed",
                &"f".repeat(64),
                false,
                CONTRACT_HASH,
            ),
        ];
        let read_ok = HashSet::from([complete_digest.clone()]);
        let result = eval(vec![complete], runs, read_ok, HashMap::new(), judge);
        let error = result.unwrap_err();
        assert!(
            error.contains("current proof is unknown"),
            "a current-affecting gap refuses the v1 document: {error}"
        );
    }

    #[test]
    fn the_walk_is_scoped_to_the_evaluated_contract() {
        // A run under another contract neither creates nor clears this
        // contract's gaps: its unreadable journal is not this evaluation's
        // gap, so nothing refuses the document.
        let mine = kept("mine", TREE, None, 1, "passed");
        let judge = HashMap::from([(mine.path.clone(), Ok(vec![]))]);
        let runs = vec![run_state(
            "othercontract",
            1,
            "completed",
            &"f".repeat(64),
            false,
            OTHER_CONTRACT,
        )];
        let doc = eval(vec![mine], runs, HashSet::new(), HashMap::new(), judge).unwrap();
        assert_eq!(doc["verdict"], "passed", "{doc}");
    }

    #[test]
    fn select_integration_the_newest_recorded_result_decides() {
        // A recorded pass and a newer recorded failure: the failure decides.
        let pass = kept("pass", TREE, Some("runp"), 5, "passed");
        let fail = kept("fail", TREE, Some("runf"), 9, "failed");
        let known = HashMap::from([
            ("runp".to_owned(), Ok(known_completed(&digest(&pass)))),
            ("runf".to_owned(), Ok(known_completed(&digest(&fail)))),
        ]);
        let judge = HashMap::from([
            (pass.path.clone(), Ok(vec![])),
            (fail.path.clone(), Ok(vec![check("outcome", false, 1)])),
        ]);
        let doc = eval(vec![pass, fail], vec![], HashSet::new(), known, judge).unwrap();
        assert_eq!(doc["verdict"], "failed", "{doc}");
    }

    #[test]
    fn select_integration_a_current_affecting_gap_forces_unknown() {
        // A clone-unknown gap from the read loop refuses the v1 document,
        // even beside a verified receipt.
        let mine = kept("mine", TREE, None, 1, "passed");
        let judge = HashMap::from([(mine.path.clone(), Ok(vec![]))]);
        let judged = judged();
        let at = at();
        let repository = repository();
        let gap = Gap {
            code: GapCode::UnreadableReceipt,
            scope: Scope::CloneUnknown,
            affects_current: true,
            run: None,
            record: Some("rcpt_x.json".to_owned()),
            path: None,
            message: "unreadable".to_owned(),
        };
        let capture = Capture::frozen(
            runs::RunsOfTree {
                runs: Vec::new(),
                gaps: Vec::new(),
            },
            vec![mine],
            HashSet::new(),
            vec![gap],
            HashMap::new(),
            judge,
        );
        let result = evaluate(
            &judged,
            &at,
            Path::new("sykli.json"),
            &repository,
            Shadow::default(),
            Vec::new(),
            &capture,
        );
        let error = result.unwrap_err();
        assert!(error.contains("current proof is unknown"), "{error}");
    }

    #[test]
    fn select_integration_a_running_run_with_no_evidence_is_pending() {
        let runs = vec![run_state("running", 1, "running", "", true, CONTRACT_HASH)];
        let doc = eval(vec![], runs, HashSet::new(), HashMap::new(), HashMap::new()).unwrap();
        assert_eq!(doc["verdict"], "pending", "{doc}");
    }
}

#[cfg(test)]
mod tests {
    use super::review_token;
    use crate::review::Unresolved;

    fn unresolved() -> Unresolved {
        Unresolved {
            head: "abc123".to_string(),
            finding: Some(0),
            text: "a blocking finding".to_string(),
        }
    }

    /// Regression: an unreadable earlier-round chain used to read the
    /// review's own level (`fine`/`look`) even though the pre-push hook
    /// refuses the same review (`ensure_passable` propagates the error).
    /// Status and hook must agree: a passing review with an unreadable chain
    /// reads `unpinned`, never `fine`/`look`.
    #[test]
    fn an_unreadable_chain_never_reads_passing() {
        let chain: Result<Vec<Unresolved>, String> = Err("no note on the earlier head".to_string());
        assert_eq!(review_token(true, "fine", &chain), "unpinned");
        assert_eq!(review_token(true, "look", &chain), "unpinned");
        // A blocking review reads `blocking` regardless of the chain.
        assert_eq!(review_token(false, "blocking", &chain), "blocking");
    }

    #[test]
    fn a_clean_chain_reads_the_reviews_own_level() {
        let clean: Result<Vec<Unresolved>, String> = Ok(Vec::new());
        assert_eq!(review_token(true, "fine", &clean), "fine");
        assert_eq!(review_token(true, "look", &clean), "look");
        assert_eq!(review_token(true, "overruled", &clean), "overruled");
        assert_eq!(review_token(false, "blocking", &clean), "blocking");
    }

    #[test]
    fn unpinned_findings_read_unpinned_only_when_passing() {
        let missing: Result<Vec<Unresolved>, String> = Ok(vec![unresolved()]);
        assert_eq!(review_token(true, "fine", &missing), "unpinned");
        assert_eq!(review_token(true, "look", &missing), "unpinned");
        // A blocking review reads `blocking`, never `unpinned`.
        assert_eq!(review_token(false, "blocking", &missing), "blocking");
    }
}
