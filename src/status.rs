//! Read evidence for commits and branches without running the gate.
use super::*;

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
/// for REV's tree and contract decides (a concluded failed run whose receipt
/// is gone counts too), so a rerun that passes after a failure passes, and a
/// failure after a pass fails. A result no run recorded has only the time it
/// claims: it never outranks a recorded failure, whatever that time, and a
/// failure it claims after the newest recorded pass is not ignored either;
/// either way the verdict is `conflict`, and `conflict` says why. With no
/// recorded result, the newest receipt decides.
#[cfg(unix)]
pub(super) fn commit_status(rev: &str, contract_path: &Path) -> Result<serde_json::Value, String> {
    let repository = repo::repository()
        .map_err(|_| "not inside a git repository; --commit names a commit".to_string())?;
    let (judged, at) = commit_facts(repository, rev, contract_path)?;
    status_of(&judged, &at, contract_path, &kept_receipts(repository))
}

/// A receipt this clone keeps, read: where it is, its bytes, and what it says.
#[cfg(unix)]
struct Kept {
    path: PathBuf,
    bytes: Vec<u8>,
    receipt: serde_json::Value,
}

#[cfg(unix)]
fn read_kept(path: PathBuf) -> Option<Kept> {
    let bytes = fs::read(&path).ok()?;
    let receipt = serde_json::from_slice(&bytes).ok()?;
    Some(Kept {
        path,
        bytes,
        receipt,
    })
}

/// Every receipt this clone keeps outside its runs, read once: this
/// worktree's `.sykli/receipt.json` and `.sykli/receipts`, and those the
/// pre-push hook kept in the common git directory.
#[cfg(unix)]
fn kept_receipts(repository: &repo::Repository) -> Vec<Kept> {
    let mut candidates = vec![repository.root.join(".sykli/receipt.json")];
    for directory in [
        repository.root.join(".sykli/receipts"),
        repository.common_dir.join("sykli/receipts"),
    ] {
        if let Ok(entries) = fs::read_dir(directory) {
            candidates.extend(
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "json")),
            );
        }
    }
    candidates.into_iter().filter_map(read_kept).collect()
}

/// `status --commit` for a commit whose facts are read, judging the
/// receipts `kept` and those of the runs of its tree.
#[cfg(unix)]
fn status_of(
    judged: &Judged,
    at: &CommitAt,
    contract_path: &Path,
    kept: &[Kept],
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let (runs, gaps) = runs::runs_of_tree(&at.tree)?;
    // WP-02 B1: the structured gaps are projected back to today's exact
    // legacy shape; emission is unchanged until the projectors land (C/D).
    let unreadable: Vec<serde_json::Value> = gaps
        .iter()
        .map(crate::evaluate::Gap::to_legacy_unreadable_run)
        .collect();
    // A run's receipt where it was written, and the copy the run kept, which
    // outlives the worktree that wrote it; one receipt is judged once.
    let of_runs = runs
        .iter()
        .flat_map(|run| {
            [&run["receipt"]["path"], &run["receipt"]["kept"]["path"]]
                .into_iter()
                .filter_map(|path| path.as_str().map(PathBuf::from))
        })
        .filter_map(read_kept)
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut current = Vec::new();
    let mut historical = Vec::new();
    for Kept {
        path,
        bytes,
        receipt,
    } in kept.iter().chain(&of_runs)
    {
        if receipt["subject"]["tree_oid"].as_str() != Some(at.tree.as_str()) {
            continue;
        }
        let digest = sha256(bytes);
        if !seen.insert(digest.clone()) {
            continue;
        }
        let path = spelled(path);
        // A receipt whose run this clone keeps (or pruned) counts only once
        // that run has concluded with it: a coordinator stopped, or fenced
        // off, between the receipt and its conclusion did not finish the
        // run. One whose run's journal cannot be read is not current either.
        let mut retried = Vec::new();
        let named = match receipt["run"].as_str() {
            Some(run) => Some((run, runs::known(run)?)),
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
            None => match judge(&path, Ok((judged, at))) {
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
            "refusal": refusal_line,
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

    // Every result for REV: current receipts, and the failure of a run of
    // this tree and contract that concluded failed and whose receipt is gone.
    struct Evidence {
        passed: bool,
        recorded: bool,
        at: u64,
        what: String,
    }
    let mut evidence = current
        .iter()
        .filter(|entry| entry["judgement"] != "partial")
        .map(|entry| Evidence {
            passed: entry["judgement"] == "verified",
            recorded: entry["recorded"] == true,
            at: entry["started_at_ms"].as_u64().unwrap_or(0),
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
        .collect::<Vec<_>>();
    evidence.extend(
        runs.iter()
            .filter(|run| {
                run["state"] == "completed"
                    && matches!(run["outcome"].as_str(), Some("failed" | "errored"))
                    && run["contract_digest"] == judged.hash.as_str()
                    && run["receipt"]["present"] == false
                    // Its kept copy stands in only when it is current
                    // evidence itself.
                    && !current
                        .iter()
                        .any(|entry| entry["digest"] == run["receipt"]["digest"])
            })
            .map(|run| Evidence {
                passed: false,
                recorded: true,
                at: run["requested_at_ms"].as_u64().unwrap_or(0),
                what: format!(
                    "run {} (its receipt is gone)",
                    run["run"].as_str().unwrap_or("?")
                ),
            }),
    );
    // The newest, a failure on a tie.
    let newest = |recorded: bool| {
        evidence
            .iter()
            .filter(|result| result.recorded == recorded)
            .max_by_key(|result| (result.at, !result.passed))
    };
    let (verdict, conflict) = match newest(true) {
        Some(last) if last.passed => match evidence
            .iter()
            .find(|result| !result.recorded && !result.passed && result.at > last.at)
        {
            Some(failure) => (
                "conflict",
                Some(format!(
                    "{} failed, claiming a time after the pass {} recorded",
                    failure.what, last.what
                )),
            ),
            None => ("passed", None),
        },
        Some(last) => match evidence
            .iter()
            .find(|result| !result.recorded && result.passed)
        {
            Some(pass) => (
                "conflict",
                Some(format!(
                    "{} passed, but no run in this clone recorded it, and {} failed",
                    pass.what, last.what
                )),
            ),
            None => ("failed", None),
        },
        None => match newest(false) {
            Some(last) if last.passed => ("passed", None),
            Some(_) => ("failed", None),
            None if runs
                .iter()
                .any(|run| matches!(run["state"].as_str(), Some("requested" | "running"))) =>
            {
                ("pending", None)
            }
            None if current.iter().any(|entry| entry["judgement"] == "partial") => {
                ("partial", None)
            }
            None => ("none", None),
        },
    };
    let runs = runs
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
        "unreadable_runs": unreadable,
        "trust": TRUST,
    }))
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
            lines.push(format!(
                "  {} {} ({}){}",
                entry["judgement"].as_str().unwrap_or("?"),
                entry["receipt"].as_str().unwrap_or("?"),
                entry["outcome"].as_str().unwrap_or("?"),
                entry["refusal"]
                    .as_str()
                    .map(|refusal| format!(": {refusal}"))
                    .unwrap_or_default()
            ));
        }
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
/// and nothing else. Git is asked a fixed number of times however many
/// branches there are: `for-each-ref` for the branches and again for how far
/// each is from the base, `notes list` for the reviews, and one `cat-file
/// --batch` for every commit, its contract and inputs, and every review.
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

    let kept = kept_receipts(repository);
    let forbidden = review::Forbidden::of(repository);
    let proofs = revs
        .iter()
        .zip(&facts)
        .map(|(rev, fact)| {
            let verdict = fact
                .as_ref()
                .map_err(String::clone)
                .and_then(|(judged, at)| {
                    status_of(judged, at, &contract, &kept)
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
        // The reviewer's evidence, wherever a review is kept for the tree.
        let mut reviewer = serde_json::Value::Null;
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
                        Ok(record) if record.overruled.is_some() => "overruled".to_string(),
                        Ok(record) => record.level.to_string(),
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
    }
    if branches.is_empty() {
        text.push_str("no local branch\n");
    }
    text
}
