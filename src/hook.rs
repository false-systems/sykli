//! Git hook entrypoints. They check the tree a commit actually carries, never
//! merely the files on disk, and they only refuse: nothing is staged, stashed
//! or rewritten on the operator's behalf.

use crate::{
    commit_tree_oid, git, judge, load_pinned, refusal, repo, resolve_contract, run, verify,
};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const REFUSED: u8 = 3;
const CANNOT_EVALUATE: u8 = 2;

/// Git runs hooks from the repository root; make sure of it, since the
/// contract and receipts are looked for there.
fn enter_repository(hook: &str) -> Result<&'static repo::Repository, ExitCode> {
    let repository = repo::repository().map_err(|_| {
        eprintln!("sykli hook {hook}: not inside a git repository");
        ExitCode::from(CANNOT_EVALUATE)
    })?;
    std::env::set_current_dir(&repository.root).map_err(|error| {
        eprintln!(
            "sykli hook {hook}: cannot enter {}: {error}",
            repository.root.display()
        );
        ExitCode::from(CANNOT_EVALUATE)
    })?;
    Ok(repository)
}

/// The root's contract, as `run` would pick it: `sykli.rs`, else `sykli.json`.
fn root_contract() -> Option<PathBuf> {
    let contract = resolve_contract(PathBuf::from("sykli.rs"));
    contract.exists().then_some(contract)
}

/// Paths a git listing prints with `-z`, for messages.
fn git_names(args: &[&str]) -> Result<Vec<String>, String> {
    let output = crate::child::output_bounded(repo::git_command().args(args), "git")?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect())
}

fn listing(names: &[String]) -> String {
    const SHOWN: usize = 5;
    let mut shown = names.iter().take(SHOWN).cloned().collect::<Vec<_>>();
    if names.len() > SHOWN {
        shown.push(format!("and {} more", names.len() - SHOWN));
    }
    shown.join(", ")
}

/// Why a run now would not check the tree being committed, if it would not.
/// A run hashes every non-ignored file on disk; the commit carries the index.
/// Respects `GIT_INDEX_FILE`, so `commit -a` and `commit PATH` compare against
/// the index git is about to commit.
fn disk_differs_from_commit() -> Result<Option<String>, String> {
    let unstaged = git_names(&["diff", "--name-only", "-z"])?;
    if !unstaged.is_empty() {
        return Ok(Some(format!(
            "what is on disk for {} differs from what this commit carries (unstaged, or left out \
             of a partial commit), so a run would check other content; stage it (git add) or set \
             it aside, then commit again",
            listing(&unstaged)
        )));
    }
    let untracked = git_names(&["ls-files", "--others", "--exclude-standard", "-z"])?
        .into_iter()
        .filter(|name| !name.starts_with(".sykli/"))
        .collect::<Vec<_>>();
    if !untracked.is_empty() {
        return Ok(Some(format!(
            "{} untracked, so a run would include files the commit does not carry; \
             add, ignore or remove them, then commit again",
            listing(&untracked)
        )));
    }
    Ok(None)
}

/// A contract named with `--contract` (already absolute), which must exist:
/// a gate that was asked for and is missing cannot pass for one.
fn named_contract(hook: &str, contract: &Path) -> Result<PathBuf, ExitCode> {
    if contract.is_file() {
        return Ok(contract.to_path_buf());
    }
    eprintln!(
        "sykli hook {hook}: cannot evaluate: the contract {} does not exist",
        contract.display()
    );
    Err(ExitCode::from(CANNOT_EVALUATE))
}

/// `sykli hook pre-commit`: the graph must pass on exactly the staged tree.
/// `contract`, when given, is run instead of the repository's own, such as
/// a contract kept outside the repository.
pub(crate) fn pre_commit(contract: Option<&Path>) -> ExitCode {
    const HOOK: &str = "pre-commit";
    let root = match enter_repository(HOOK) {
        Ok(root) => root,
        Err(code) => return code,
    };
    let contract = match contract.map(|contract| named_contract(HOOK, contract)) {
        Some(Ok(contract)) => contract,
        Some(Err(code)) => return code,
        None => match root_contract() {
            Some(contract) => contract,
            None => {
                eprintln!(
                    "sykli hook {HOOK}: no sykli.json or sykli.rs in {}; nothing to check",
                    root.root.display()
                );
                return ExitCode::SUCCESS;
            }
        },
    };
    // The HEAD probe distinguishes the quiet "no commit yet" (exit 1, no
    // message) from every other failure: a timeout, an over-cap answer or
    // a broken repository is not a first commit and must not bypass the
    // checks (WP-11 review round 2, blocking).
    match crate::child::output_bounded(
        repo::git_command().args(["rev-parse", "--verify", "--quiet", "HEAD"]),
        "git",
    ) {
        Ok(output) if output.status.success() => {}
        Ok(output) if output.status.code() == Some(1) && output.stderr.is_empty() => {
            eprintln!(
                "sykli hook {HOOK}: no commit yet, and a receipt binds to one; the first commit is not checked"
            );
            return ExitCode::SUCCESS;
        }
        Ok(output) => {
            eprintln!(
                "sykli hook {HOOK}: cannot check the commit: git rev-parse HEAD: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            return ExitCode::from(CANNOT_EVALUATE);
        }
        Err(error) => {
            eprintln!("sykli hook {HOOK}: cannot check the commit: {error}");
            return ExitCode::from(CANNOT_EVALUATE);
        }
    }
    let refuse = |reason: String| {
        eprintln!("sykli hook {HOOK}: refusing the commit: {reason}");
        ExitCode::from(REFUSED)
    };
    let cannot = |error: String| {
        eprintln!("sykli hook {HOOK}: cannot check the commit: {error}");
        ExitCode::from(CANNOT_EVALUATE)
    };
    match disk_differs_from_commit() {
        Ok(None) => {}
        Ok(Some(reason)) => return refuse(reason),
        Err(error) => return cannot(error),
    }
    let receipt = match load_pinned(&contract).and_then(|((loaded, levels, hash), lock)| {
        run(&contract, &loaded, &levels, hash, lock, false, false, &[])
    }) {
        Ok(crate::Ran::Concluded {
            passed: true,
            receipt,
        }) => receipt,
        Ok(crate::Ran::Concluded {
            passed: false,
            receipt,
        }) => {
            return refuse(format!(
                "the graph failed on the staged tree; see {}",
                receipt.display()
            ));
        }
        Ok(crate::Ran::Partial) => {
            return refuse("partial runs cannot prove the staged tree".into());
        }
        Ok(crate::Ran::Interrupted { run, signal }) => {
            return cannot(format!(
                "the run was stopped by signal {signal} (run {run}); nothing was judged"
            ));
        }
        Ok(crate::Ran::Detached { .. }) => unreachable!("a hook never detaches"),
        Err(error) => return cannot(error),
    };
    match verify(&receipt, &contract, None) {
        Ok(checks) => {
            if let Some(failed) = checks.iter().find(|check| !check.ok) {
                return refuse(format!(
                    "the run's receipt does not verify: {}",
                    refusal(failed)
                ));
            }
        }
        Err(error) => return cannot(error),
    }
    // The checks above are early, readable refusals; this is the guarantee.
    // `git diff` is silent for assume-unchanged and skip-worktree files, so
    // compare the tree that ran with the tree the index will commit.
    let ran = std::fs::read(&receipt)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|receipt| receipt["subject"]["tree_oid"].as_str().map(String::from));
    let committed = git(&["write-tree"]).and_then(|tree| commit_tree_oid(Path::new("."), &tree));
    match (ran, committed) {
        (Some(ran), Ok(committed)) if ran == committed => {
            // Keep the receipt where it outlives the worktree and `verify
            // --commit` finds it, as an accepted push keeps its own: a commit
            // made through this hook is then proven the moment it exists,
            // and a merge of it carries the proof. A worktree's `.sykli/` is
            // not that: it goes when the worktree does.
            let kept = std::fs::read(&receipt)
                .map_err(|error| format!("{}: {error}", receipt.display()))
                .and_then(|bytes| keep_evidence(&root.common_dir, &bytes));
            match kept {
                Ok(kept) => eprintln!(
                    "sykli hook {HOOK}: the staged tree passed; kept {}",
                    kept.display()
                ),
                Err(error) => eprintln!(
                    "sykli hook {HOOK}: the staged tree passed (the receipt was not kept: {error})"
                ),
            }
            ExitCode::SUCCESS
        }
        (Some(ran), Ok(committed)) => refuse(format!(
            "the run's tree {ran} is not the tree being committed {committed}; a file marked \
             assume-unchanged or skip-worktree differs from what is staged (`git ls-files -v` marks them)"
        )),
        (None, _) => cannot(format!("cannot read the tree from {}", receipt.display())),
        (_, Err(error)) => cannot(error),
    }
}

/// One line of git's pre-push input.
struct Update {
    local_ref: String,
    local_sha: String,
    remote_ref: String,
    remote_sha: String,
}

fn updates(input: &str) -> Result<Vec<Update>, String> {
    let object_id =
        |id: &str| matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    input
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(
            |line| match line.split_whitespace().collect::<Vec<_>>()[..] {
                [local_ref, local_sha, remote_ref, remote_sha]
                    if object_id(local_sha) && object_id(remote_sha) =>
                {
                    Ok(Update {
                        local_ref: local_ref.into(),
                        local_sha: local_sha.into(),
                        remote_ref: remote_ref.into(),
                        remote_sha: remote_sha.into(),
                    })
                }
                _ => Err(format!("unexpected pre-push input line {line:?}")),
            },
        )
        .collect()
}

/// An all-zero object id: git's "no such ref" in pre-push lines.
fn absent(sha: &str) -> bool {
    sha.bytes().all(|byte| byte == b'0')
}

/// How the gated branches were chosen.
pub(crate) enum Chosen {
    /// Named with `--branch`, or the default branch `refs/remotes/REMOTE/HEAD` names.
    Known,
    /// No `refs/remotes/REMOTE/HEAD`: `main` and `master` are gated.
    Unset,
    /// `refs/remotes/REMOTE/HEAD` names this ref, which does not exist (the
    /// default branch was renamed or deleted, then pruned): gating it would
    /// gate nothing, so `main` and `master` are gated instead.
    Stale(String),
}

/// What `refs/remotes/REMOTE/HEAD` names. It is read where git's files
/// backend keeps it, a loose file in the common directory (a symbolic ref is
/// never packed), and parsed as git parses it: `ref:`, any whitespace, the
/// target. No git runs for that. Git is asked whenever the file cannot be
/// read that way: refs kept another way (reftable), a symbolic link, a file
/// that does not parse, or a remote name that is not one by git's rules (so
/// no path is ever built from it).
pub(crate) fn remote_head(repository: &repo::Repository, remote: &str) -> Option<String> {
    let name = format!("refs/remotes/{remote}/HEAD");
    let ask_git = || git(&["symbolic-ref", "--quiet", &name]).ok();
    if !repo::remote_name(remote) || repository.common_dir.join("reftable").is_dir() {
        return ask_git();
    }
    let file = repository.common_dir.join(&name);
    match std::fs::symlink_metadata(&file) {
        Err(_) => return None,
        Ok(meta) if meta.file_type().is_symlink() => return ask_git(),
        Ok(_) => {}
    }
    let parsed = std::fs::read_to_string(&file).ok().and_then(|text| {
        let target = text.strip_prefix("ref:")?.trim();
        (!target.is_empty()).then(|| target.to_string())
    });
    parsed.or_else(ask_git)
}

/// The remote's default branch as `refs/remotes/REMOTE/HEAD` names it, when
/// the ref it names exists (`target` is the ref, and `exists` says whether
/// it does, as one batch answered); else `main` and `master`.
pub(crate) fn default_branches(
    remote: Option<&str>,
    target: Option<&str>,
    exists: bool,
) -> (Vec<String>, Chosen) {
    let fallback = || vec!["refs/heads/main".into(), "refs/heads/master".into()];
    let (Some(remote), Some(target)) = (remote, target) else {
        return (fallback(), Chosen::Unset);
    };
    let Some(branch) = target.strip_prefix(&format!("refs/remotes/{remote}/")) else {
        return (fallback(), Chosen::Unset);
    };
    if !exists {
        return (fallback(), Chosen::Stale(target.to_string()));
    }
    (vec![format!("refs/heads/{branch}")], Chosen::Known)
}

/// The refs `--branch` names: exactly `refs/heads/BRANCH` for each. A value
/// that is not a branch name would gate nothing, so it is an error instead.
/// Checked by git's own rules for ref names, in this process
/// (`repo::branch_name`), including the two `git branch` refuses: `HEAD` and
/// a leading `-`.
fn named_branches(branches: &[String]) -> Result<Vec<String>, String> {
    branches
        .iter()
        .map(|branch| {
            if !repo::branch_name(branch) {
                return Err(format!(
                    "--branch {branch:?} is not a branch name; name it as `git push REMOTE NAME` \
                     would (main, not refs/heads/main)"
                ));
            }
            Ok(format!("refs/heads/{branch}"))
        })
        .collect()
}

/// The root contracts a commit may carry, as the hook gates on them:
/// `sykli.json`, else `sykli.rs` (which `verify --commit` cannot read, so it
/// refuses).
pub(crate) const ROOT_CONTRACTS: [&str; 2] = ["sykli.json", "sykli.rs"];

/// The root contract `commit` carries, from the batch's answers.
pub(crate) fn contract_in(answers: &crate::Answers, commit: &str) -> Option<PathBuf> {
    ROOT_CONTRACTS
        .into_iter()
        .find(|name| crate::answer(answers, &format!("{commit}:{name}")).is_some())
        .map(PathBuf::from)
}

/// The remote-tracking branch a pushed ref replaces, `refs/remotes/R/B`.
fn tracking(update: &Update, remote: Option<&str>) -> Option<String> {
    let branch = update.remote_ref.strip_prefix("refs/heads/")?;
    Some(format!("refs/remotes/{}/{branch}", remote?))
}

/// What the remote's branch points at before this push, as far as this
/// repository knows: the line's remote sha when its commit is here, else the
/// remote-tracking branch. Its id, and the name the batch asked about it by.
fn remote_tip(
    answers: &crate::Answers,
    update: &Update,
    remote: Option<&str>,
) -> Option<(String, String)> {
    if !absent(&update.remote_sha)
        && crate::answer(answers, &format!("{}^{{commit}}", update.remote_sha)).is_some()
    {
        return Some((update.remote_sha.clone(), update.remote_sha.clone()));
    }
    let tracking = tracking(update, remote)?;
    crate::answer(answers, &tracking).map(|object| (object.id.clone(), tracking))
}

/// Every name the push's checks need from git, asked at once: for each
/// pushed branch, its commit and tree; the contract and lock it carries (or
/// the named contract, when that is inside the worktree); and, when no
/// contract is named, whether the branch it replaces had one.
fn questions(
    pushed: &[&Update],
    remote: Option<&str>,
    gate: &Option<(PathBuf, bool)>,
    head_target: Option<&str>,
) -> Vec<String> {
    let mut names = Vec::new();
    names.extend(head_target.map(str::to_string));
    for update in pushed
        .iter()
        .filter(|update| update.remote_ref.starts_with("refs/heads/"))
    {
        let sha = &update.local_sha;
        names.extend(crate::commit_names(sha));
        // For the review: whether this clone has the tip the push replaces,
        // and where its own copy of that branch is.
        if !absent(&update.remote_sha) {
            names.push(format!("{}^{{commit}}", update.remote_sha));
        }
        names.extend(tracking(update, remote));
        match gate {
            Some((_, true)) => {}
            Some((contract, false)) => {
                if let Ok(inside) = crate::ContractNames::new(sha, contract) {
                    names.extend(inside.names());
                }
                // The tip's, for the landing workflow it had.
                if !absent(&update.remote_sha) {
                    if let Ok(tip) = crate::ContractNames::new(&update.remote_sha, contract) {
                        names.extend(tip.names());
                    }
                }
            }
            None => {
                for root in ROOT_CONTRACTS {
                    if let Ok(inside) = crate::ContractNames::new(sha, Path::new(root)) {
                        names.extend(inside.names());
                    }
                }
                let mut tips = Vec::new();
                if !absent(&update.remote_sha) {
                    names.push(format!("{}^{{commit}}", update.remote_sha));
                    tips.push(update.remote_sha.clone());
                }
                if let Some(tracking) = tracking(update, remote) {
                    names.push(tracking.clone());
                    tips.push(tracking);
                }
                for tip in tips {
                    names.extend(ROOT_CONTRACTS.map(|name| format!("{tip}:{name}")));
                }
            }
        }
    }
    names
}

/// Where the declared symbolic links of the judged pushes lead: the names to
/// read in the round after their inputs. `gated` picks the pushes to gated
/// branches, or else those to other branches (`--share`), which are read
/// apart so that what cannot be read there stops nothing.
fn link_rounds(
    steps: &[Step<'_>],
    gated: bool,
    outside_judged: &Option<Result<crate::Judged, String>>,
    answers: &crate::Answers,
) -> Result<Vec<String>, String> {
    let mut around = Vec::new();
    for step in steps {
        let Step::Judge {
            update,
            gated: this,
            at,
            owned,
            ..
        } = step
        else {
            continue;
        };
        if *this != gated {
            continue;
        }
        let judged = match (outside_judged, owned.as_ref()) {
            (Some(judged), _) => judged.as_ref().ok(),
            (None, Some(owned)) => owned.as_ref().ok(),
            (None, None) => None,
        };
        if let (Some(judged), Ok(_)) = (judged, at.as_ref()) {
            around.extend(crate::link_target_names(
                &update.local_sha,
                &judged.contract,
                answers,
            )?);
        }
    }
    Ok(around)
}

/// Receipts this worktree holds whose tree is `tree`, newest first: the
/// documented gate's `.sykli/receipt.json` and every receipt `run` wrote.
fn receipts_of(tree: &str) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from(".sykli/receipt.json")];
    if let Ok(entries) = std::fs::read_dir(".sykli/receipts") {
        paths.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json")),
        );
    }
    let mut found = paths
        .into_iter()
        .filter_map(|path| {
            let receipt: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            (receipt["subject"]["tree_oid"].as_str() == Some(tree))
                .then(|| (receipt["started_at_ms"].as_u64().unwrap_or(0), path))
        })
        .collect::<Vec<_>>();
    found.sort_by_key(|(started, _)| std::cmp::Reverse(*started));
    found.into_iter().map(|(_, path)| path).collect()
}

/// A receipt in this worktree that passes `verify --commit` for a commit,
/// judged against facts already read, with the bytes that verified (read
/// before and after, and the same), or why there is none. Kept evidence is
/// those bytes, never a second read of the path.
fn receipt_for(
    at: Result<&crate::CommitAt, &str>,
    judged: Result<&crate::Judged, &str>,
) -> Result<(PathBuf, Vec<u8>), String> {
    let at = at.map_err(str::to_string)?;
    let candidates = receipts_of(&at.tree);
    let mut newest_refusal = None;
    for receipt in candidates {
        let before = std::fs::read(&receipt).ok();
        let refused = match judge(&receipt, judged.map(|judged| (judged, at))) {
            Ok(checks) => match checks.iter().find(|check| !check.ok) {
                None => match before {
                    Some(bytes) if std::fs::read(&receipt).ok().as_ref() == Some(&bytes) => {
                        return Ok((receipt, bytes));
                    }
                    _ => "the receipt changed while it was verified".into(),
                },
                Some(failed) => refusal(failed),
            },
            Err(error) => error,
        };
        newest_refusal.get_or_insert(format!("{}: {refused}", receipt.display()));
    }
    Err(match newest_refusal {
        Some(refused) => format!("no receipt of its tree verifies; the newest says {refused}"),
        None => "no receipt in this worktree is a run of its tree".into(),
    })
}

/// What the pre-push hook does with one gated ref, decided before any
/// verdict is printed.
enum Step<'a> {
    /// The pushed commit carries no contract: `tip` is the commit the branch
    /// had when it carried one, so the push would take the gate off.
    Ungated {
        update: &'a Update,
        tip: Option<String>,
    },
    /// A named contract inside the worktree that the commit does not carry.
    NotCarried {
        update: &'a Update,
        contract: PathBuf,
    },
    /// A receipt must verify for the commit: its facts, and the contract
    /// judged from the commit (`owned`) unless a named outside contract is.
    Judge {
        update: &'a Update,
        contract: PathBuf,
        outside: bool,
        /// A push to a gated branch; else one to another branch, judged only to
        /// find a receipt to share (`--share`).
        gated: bool,
        at: Box<Result<crate::CommitAt, String>>,
        owned: Box<Option<Result<crate::Judged, String>>>,
    },
}

/// What would let a refused push through. While the contract differs from
/// its own lock no run can pass, so that says to re-lock; otherwise, to run.
fn next_step(contract: &Path, drifted: bool, outside: bool, short: &str) -> String {
    let contract_path = contract.display();
    if !drifted {
        return format!(
            "to produce a receipt, check out {short} with nothing uncommitted and run: sykli run {contract_path}"
        );
    }
    if outside {
        format!(
            "the contract differs from its lock; to accept the edit, run: sykli lock {contract_path}, \
             then check out {short} with nothing uncommitted and run: sykli run {contract_path}"
        )
    } else {
        format!(
            "the contract in {short} differs from its lock; run: sykli lock {contract_path}, \
             commit the lock, and run: sykli run {contract_path} on that commit"
        )
    }
}

/// A push whose receipt verified: to a gated branch (and, on Linux and macOS,
/// whose review counts), what is shared and kept for it; to another branch
/// with `--share`, the receipt that is shared and nothing more.
struct Accepted {
    short: String,
    /// The commit's tree, which its review and its shared receipt are on.
    #[cfg_attr(not(unix), allow(dead_code))]
    tree: String,
    /// The bytes of the receipt that verified.
    receipt: Vec<u8>,
}

/// Where receipts travel: one note per tree, the receipt as `run` wrote it.
#[cfg(unix)]
pub(crate) const RECEIPTS: &str = "refs/notes/sykli/receipt";

/// The notes a push to a gated branch shares: one review, one receipt and
/// one person's approval per tree, those this clone holds.
#[cfg(unix)]
const SHARED: [&str; 3] = [crate::review::NOTES, RECEIPTS, crate::land::NOTES];

/// How long a push waits while another push of the same clone shares its
/// evidence: a fetch and a push of notes, at the network's pace.
#[cfg(unix)]
pub(crate) const SHARE_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// The first twelve characters of an object id, for messages; of text
/// that is no id (a note's), never a character cut in two.
#[cfg(unix)]
fn short_id(id: &str) -> &str {
    crate::land::short(id)
}

/// What a push to a gated branch is judged against beyond its receipt: the
/// pushed commit's `land` and the tip's, and the contract they are in.
#[cfg(unix)]
struct Landing<'a> {
    pushed: Option<&'a sykli::Land>,
    base: crate::land::Base<'a>,
    contract: &'a Path,
}

/// Whether the pushed commit may land on the branch beyond its receipt: the
/// tip the push replaces (the remote sha git named) is an ancestor of the
/// commit; then what `land::needs` asks, in order: a review of the commit's
/// tree against exactly that tip (`reviewed`), and a person's approval of it
/// against exactly that tip (`approved`). A branch new on the remote has no
/// tip to judge against. `Ok(Ok(said))` lets it by, `Ok(Err(missing))`
/// refuses it with everything that is missing, each with the command that
/// supplies it, and `Err` is what could not be told.
#[cfg(unix)]
fn landed(
    repository: &repo::Repository,
    update: &Update,
    tree: &str,
    answers: &crate::Answers,
    remote: Option<&str>,
    branch_named: bool,
    landing: &Landing<'_>,
) -> Result<Result<Vec<String>, Vec<String>>, String> {
    let root = repository.root.as_path();
    let short = short_id(&update.local_sha);
    let (named_remote, branch, on) = pushed_to(update, remote);
    let tip = update.remote_sha.as_str();
    if absent(tip) {
        return Ok(Ok(vec![format!(
            "{on} is new: there is no tip to review {short} against, so no review is asked"
        )]));
    }
    if tip == update.local_sha {
        return Ok(Ok(vec![format!("{on} is already {short}")]));
    }
    let tip_short = short_id(tip);
    if crate::answer(answers, &format!("{tip}^{{commit}}")).is_none() {
        return Ok(Err(vec![format!(
            "{on} is at {tip_short}, which this clone does not have: fetch it (git fetch \
             {named_remote}), merge it in, then prove and review the result"
        )]));
    }
    if !is_ancestor(root, tip, &update.local_sha)? {
        return Ok(Err(vec![format!(
            "{on} ({tip_short}) has commits {short} lacks: merge it in, then prove and review \
             the result"
        )]));
    }
    let needs = crate::land::needs(landing.pushed, landing.base, || {
        crate::land::changed(root, tip, &update.local_sha)
    })?;
    let (mut said, mut missing) = (Vec::new(), Vec::new());
    if needs.review {
        match reviewed(repository, update, tree, answers, remote, branch_named)? {
            Ok(fine) => said.push(fine),
            Err(why) => missing.push(why),
        }
    } else {
        said.push(format!(
            "{short}: the contract asks for no review (land.review is off)"
        ));
    }
    if let Some(waits) = &needs.person {
        let mut approve = "sykli approve".to_string();
        if named_remote != "origin" {
            approve.push_str(&format!(" --remote {named_remote}"));
        }
        if branch_named {
            approve.push_str(&format!(" --branch {branch}"));
        }
        let waiting = waiting(waits, landing.contract);
        let run =
            format!("a person runs, at a terminal with {short} checked out: {approve} \"<why>\"");
        let note = crate::review::read_note(root, crate::land::NOTES, tree)?;
        match crate::land::kept(note.as_deref(), tree, tip) {
            crate::land::Kept::Approved(approval) => said.push(format!(
                "{short} is approved against {on} ({tip_short}) by {}: {}",
                approval.by, approval.why
            )),
            crate::land::Kept::None => missing.push(format!(
                "{waiting}, and no person has approved {short} against {on} ({tip_short}): {run}"
            )),
            crate::land::Kept::Elsewhere(approval) => missing.push(format!(
                "{waiting}, and the approval kept for its tree is against {}, not {on} as it is \
                 now ({tip_short}): {run}",
                short_id(&approval.base)
            )),
            crate::land::Kept::Unreadable(why) => {
                missing.push(format!("{waiting}, and {why}: {run}"))
            }
        }
    }
    Ok(if missing.is_empty() {
        Ok(said)
    } else {
        Err(missing)
    })
}

/// Why a push waits for a person, as the refusal says it.
#[cfg(unix)]
fn waiting(waits: &crate::land::Waits, contract: &Path) -> String {
    let mut why = Vec::new();
    if !waits.paths.is_empty() {
        why.push(format!(
            "touches {}, which this repository's contract (land.person) says {} for a person",
            listing(&waits.paths),
            if waits.paths.len() == 1 {
                "waits"
            } else {
                "wait"
            }
        ));
    }
    if waits.workflow {
        why.push(format!(
            "changes the landing workflow itself (land in {}), which always waits for a person",
            contract.display()
        ));
    }
    format!("the change {}", why.join(", and "))
}

/// The remote as named in messages (`REMOTE` when git named none), the
/// branch pushed to, and the two as `REMOTE's BRANCH`.
#[cfg(unix)]
fn pushed_to<'a>(update: &'a Update, remote: Option<&'a str>) -> (&'a str, &'a str, String) {
    let branch = update
        .remote_ref
        .strip_prefix("refs/heads/")
        .unwrap_or(&update.remote_ref);
    let named_remote = remote.unwrap_or("REMOTE");
    (named_remote, branch, format!("{named_remote}'s {branch}"))
}

/// Whether the review kept for the pushed commit's tree lets it onto the
/// branch, once the tip it replaces is known to be its ancestor (`landed`):
/// the commit's tree was reviewed against exactly that tip, with the
/// reviewer's evidence `sykli review` records (`review::unproven`), not
/// blocking or overruled, and every earlier blocking finding pinned or
/// overruled. `Ok(Ok(said))` lets it by, `Ok(Err(why))` refuses
/// it with what is missing and the command that supplies it, and `Err` is
/// what could not be told.
#[cfg(unix)]
fn reviewed(
    repository: &repo::Repository,
    update: &Update,
    tree: &str,
    answers: &crate::Answers,
    remote: Option<&str>,
    branch_named: bool,
) -> Result<Result<String, String>, String> {
    use crate::review;
    let root = repository.root.as_path();
    let short = short_id(&update.local_sha);
    let (named_remote, branch, on) = pushed_to(update, remote);
    let tip = update.remote_sha.as_str();
    let tip_short = short_id(tip);
    // `sykli review` reviews against this clone's copy of the branch: when
    // that is not the tip git named, it is fetched first.
    let current = tracking(update, remote)
        .and_then(|tracking| crate::answer(answers, &tracking))
        .is_some_and(|tracking| tracking.id == tip);
    let mut review = "sykli review".to_string();
    if named_remote != "origin" {
        review.push_str(&format!(" --remote {named_remote}"));
    }
    if branch_named {
        review.push_str(&format!(" --branch {branch}"));
    }
    let run = format!(
        "{}with {short} checked out, run: {review}",
        if current {
            String::new()
        } else {
            format!("fetch it (git fetch {named_remote}), then ")
        }
    );
    let Some(record) = review::read_record(root, tree)? else {
        return Ok(Err(format!(
            "{short} is not reviewed against {on} ({tip_short}): {run}"
        )));
    };
    if record.base != tip {
        return Ok(Err(format!(
            "{short} is not reviewed against {on} as it is now ({tip_short}); the review kept \
             for its tree is against {}: {run}",
            short_id(&record.base)
        )));
    }
    let forbidden = review::Forbidden::of(repository);
    if let Some(why) = review::unproven(&record, &forbidden) {
        return Ok(Err(format!(
            "the review kept for {short} {why}; a review counts only with the evidence \
             `sykli review` records: {run}"
        )));
    }
    if review::exit_code(&record) != 0 {
        return Ok(Err(format!(
            "the review of {short} against {on} is blocking ({} finding(s)): fix it and commit, \
             or a person overrules it at a terminal with: sykli review --overrule \"<why>\"",
            record.findings.len()
        )));
    }
    if let Err(why) = review::ensure_passable(root, &record, &forbidden) {
        return Ok(Err(format!(
            "{why}; fix the earlier findings and commit, or a person overrules their earlier \
             review at a terminal"
        )));
    }
    Ok(Ok(format!(
        "{short} is reviewed {} against {on} ({tip_short}) by {} ({}){}",
        record.level,
        record.reviewer,
        review::evidence(&record),
        if record.overruled.is_some() {
            ", and a person overruled it"
        } else {
            ""
        }
    )))
}

/// Whether `ancestor` is an ancestor of `descendant` (or the same commit).
#[cfg(unix)]
fn is_ancestor(root: &Path, ancestor: &str, descendant: &str) -> Result<bool, String> {
    let status = repo::git_command()
        .current_dir(root)
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|error| format!("could not start git: {error}"))?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "git merge-base --is-ancestor {ancestor} {descendant} failed"
        )),
    }
}

/// Share the evidence of an accepted push before the branch moves: attach
/// each receipt to its tree as a note, take in the remote's notes (where
/// both hold a note for one tree, this clone's stays), and push the notes.
/// When the remote's moved meanwhile, they are taken in again and the push
/// is tried once more. Returns the notes refs pushed. That push runs this
/// hook again, for notes refs only, which pass at once. `destination` is
/// where git is pushing (the URL it names), both to take in from and to
/// push to.
/// `refs` names the notes refs taken in and pushed: a gated push shares
/// `SHARED`, the receipts of other branches (`--share`) only `RECEIPTS`, so a
/// review this clone made but did not push stays here.
#[cfg(unix)]
fn share(
    root: &Path,
    destination: &str,
    accepted: &[Accepted],
    refs: &[&'static str],
) -> Result<Vec<&'static str>, String> {
    use crate::review;
    for proven in accepted {
        review::write_note(root, RECEIPTS, &proven.tree, &proven.receipt).map_err(|error| {
            format!(
                "the receipt could not be attached to tree {}: {error}",
                proven.tree
            )
        })?;
    }
    share_notes(root, destination, refs)
}

/// Take in the sykli notes `destination` holds beside this clone's and push
/// the notes refs `refs` names back to it, so a note written here (a review
/// of a pull request head, say) reaches the clones that land (WP-13 W-5).
/// Where both hold a note for one tree, this clone's stays; when the remote
/// moved meanwhile, the notes are taken in again and the push tried once
/// more. Returns the notes refs pushed. That push runs the pre-push hook
/// again, for notes refs only, which pass at once.
#[cfg(unix)]
pub(crate) fn share_notes(
    root: &Path,
    destination: &str,
    refs: &[&'static str],
) -> Result<Vec<&'static str>, String> {
    use crate::review;
    let kept = take_in(root, destination, refs)?;
    if kept.is_empty() {
        return Err("no sykli notes here to share: nothing was written".to_string());
    }
    let mut push = vec!["push", "--quiet", destination];
    push.extend(kept.iter().copied());
    if review::git(root, &push).is_ok() {
        return Ok(kept);
    }
    // Another clone shared notes meanwhile: take them in and push once more.
    take_in(root, destination, refs)?;
    review::git(root, &push)?;
    Ok(kept)
}

/// Share the review notes of the one tree just reviewed, refusing to
/// overwrite a remote review of any other tree. The shared ref is every
/// clone's evidence, and the `ours` merge `take_in` uses keeps this clone's
/// note on a conflict — right for the tree just reviewed, wrong for a stale
/// local note that would clobber a newer remote review of an unrelated tree
/// when this clone holds conflicting local notes (review finding
/// 2026-12-29). `head_tree` is the one tree this clone may overwrite.
///
/// The check-and-publish runs under the same common-directory lease the
/// pre-push hook takes for its share, so a concurrent writer of this clone
/// cannot change the notes refs between the clobber check and the push
/// (review finding 2026-12-29). Every note writer takes the same lease —
/// `review::write_record` for the write, this function for the share — so
/// the two never interleave; they are sequential, never nested.
#[cfg(unix)]
pub(crate) fn share_notes_review(
    repository: &repo::Repository,
    destination: &str,
    refs: &[&'static str],
    head_tree: &str,
) -> Result<Vec<&'static str>, String> {
    use crate::review;
    let root = repository.root.as_path();
    // One publication of this clone at a time, on the common git directory
    // itself, so nothing is written for the lock.
    let _alone = crate::journal::Lease::alone_within(&repository.common_dir, SHARE_WAIT)
        .map_err(|error| format!("another process of this clone is sharing its notes: {error}"))?;
    let kept = take_in(root, destination, refs)?;
    if kept.is_empty() {
        return Err("no sykli notes here to share: nothing was written".to_string());
    }
    refuse_clobber(root, refs, head_tree)?;
    let mut push = vec!["push", "--quiet", destination];
    push.extend(kept.iter().copied());
    if review::git(root, &push).is_ok() {
        return Ok(kept);
    }
    // Another clone shared notes meanwhile: take them in, re-check, and
    // push once more.
    take_in(root, destination, refs)?;
    refuse_clobber(root, refs, head_tree)?;
    review::git(root, &push)?;
    Ok(kept)
}

/// Refuse when publishing would overwrite a remote review: after
/// `take_in`'s `ours` merge, only an added note (sharing a local-only
/// note) or a modified note of the tree just reviewed (its re-review) may
/// publish; anything else — a modified or deleted note of another tree, a
/// rename, a typechange — would overwrite or erase a remote review and
/// refuses. Read as a diff of the two refs with rename detection OFF,
/// whose output scales with the notes that DIFFER, not with the whole
/// shared history (review finding 2026-12-29: listing every note through
/// the bounded helper would eventually refuse all publication as the
/// shared ref grows; and with rename detection on, a deleted remote note
/// paired with a similar added local note reports as `R<score>` and
/// bypasses an M/D-only check).
///
/// A deletion paired with an addition of the SAME object and the SAME blob
/// is git reorganizing an unchanged note into fanout directories as the ref
/// grows — every note is preserved, so it is not a clobber and must not
/// refuse publication (review finding 2026-12-29).
#[cfg(unix)]
fn refuse_clobber(root: &Path, refs: &[&'static str], head_tree: &str) -> Result<(), String> {
    use crate::review;
    for notes in refs {
        let fetched = notes.replacen("refs/notes/", "refs/notes-fetched/", 1);
        // No fetched ref: the remote holds no notes to clobber.
        if review::git(root, &["rev-parse", "--verify", "--quiet", &fetched]).is_err() {
            continue;
        }
        let diff = review::git_identity(root, &["diff", "--raw", "--no-renames", &fetched, notes])?;
        check_notes_diff(&diff, head_tree, notes)?;
    }
    Ok(())
}

/// The verdict of one notes diff (pure: no git, no files). Only an added
/// note (sharing a local-only note) or a modified note of the tree just
/// reviewed (its re-review) may publish; anything else — a modified or
/// deleted note of another tree, a rename, a typechange, an unreadable
/// entry — refuses. A deletion paired with an addition of the SAME object
/// and the SAME blob is git reorganizing an unchanged note into fanout
/// directories as the ref grows: every note is preserved, so it is not a
/// clobber and must not refuse publication (review finding 2026-12-29).
///
/// `#[cfg(unix)]` like its only caller `refuse_clobber`: on Windows the
/// function would be dead code and the Windows clippy job denies warnings.
#[cfg(unix)]
fn check_notes_diff(diff: &str, head_tree: &str, notes: &str) -> Result<(), String> {
    let mut deleted: Vec<(String, String)> = Vec::new();
    let mut added: Vec<(String, String)> = Vec::new();
    for line in diff.lines() {
        // ":100644 100644 <old> <new> M\t<path>"; the status letter is
        // the last field before the tab, the path the annotated object
        // (a fanout path concatenates to it).
        let Some((meta, path)) = line.split_once('\t') else {
            continue;
        };
        let fields: Vec<&str> = meta
            .strip_prefix(':')
            .unwrap_or(meta)
            .split_whitespace()
            .collect();
        if fields.len() != 5 {
            return Err(format!(
                "refusing to publish {notes}: an unreadable diff entry"
            ));
        }
        let (old_blob, new_blob, status) = (fields[2], fields[3], fields[4]);
        let object = path.replace('/', "");
        match status {
            "A" => added.push((object, new_blob.to_string())),
            "D" => deleted.push((object, old_blob.to_string())),
            "M" if object == head_tree => {}
            _ => {
                return Err(format!(
                    "refusing to publish {notes}: this clone's ref would overwrite the remote's review of tree {object} (status {status})"
                ));
            }
        }
    }
    for (object, blob) in &deleted {
        // A re-review may replace the reviewed tree's note wholesale (a new
        // blob) while git re-lays the notes tree out (a new path): permitted,
        // like the M case — the tree just reviewed is the one tree this
        // clone may overwrite (review finding 2026-12-29).
        if object == head_tree && added.iter().any(|(added_object, _)| added_object == object) {
            continue;
        }
        // Same object, same blob, new path layout: a fanout
        // reorganisation of an unchanged note, not a clobber.
        if added.contains(&(object.clone(), blob.clone())) {
            continue;
        }
        return Err(format!(
            "refusing to publish {notes}: this clone's ref would erase the remote's review of tree {object}"
        ));
    }
    Ok(())
}

/// Fetch the sykli notes `destination` holds beside this clone's
/// (`refs/notes-fetched/sykli/*`) and merge them in, keeping this clone's
/// note where both hold one for a tree (`git notes merge -s ours`). Returns
/// those of `refs` this clone holds afterwards.
#[cfg(unix)]
fn take_in(
    root: &Path,
    destination: &str,
    refs: &[&'static str],
) -> Result<Vec<&'static str>, String> {
    use crate::review;
    review::git(
        root,
        &[
            "fetch",
            "--quiet",
            "--prune",
            destination,
            "+refs/notes/sykli/*:refs/notes-fetched/sykli/*",
        ],
    )?;
    let listed = review::git_identity(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/notes/sykli/",
            "refs/notes-fetched/sykli/",
        ],
    )?;
    let present = listed.lines().collect::<std::collections::BTreeSet<_>>();
    let mut kept = Vec::new();
    for notes in refs.iter().copied() {
        let fetched = notes.replacen("refs/notes/", "refs/notes-fetched/", 1);
        let here = present.contains(notes);
        if present.contains(fetched.as_str()) {
            if here {
                review::git(
                    root,
                    &[
                        "notes", "--ref", notes, "merge", "--quiet", "-s", "ours", &fetched,
                    ],
                )?;
            } else {
                review::git(root, &["update-ref", notes, &fetched])?;
            }
            kept.push(notes);
        } else if here {
            kept.push(notes);
        }
    }
    Ok(kept)
}

/// `sykli hook pre-push`: the decision whether code may go to the default
/// branch. A push that moves it needs a clean, passing receipt of exactly the
/// commit it pushes and, on Linux and macOS, a review of that commit's tree
/// against exactly the tip it replaces, which must be its ancestor; then the
/// receipt and the review are shared with the remote before the branch moves
/// (`share`). Whether a push is gated is decided from the commits, never from
/// the working tree: the pushed commit's contract gates it, and a commit that
/// drops the contract the branch had, or a deletion of the branch, is
/// refused, so taking the gate off takes an explicit `--no-verify`.
///
/// With `contract`, that contract gates every push to a gated branch,
/// whatever the commits carry: a person's own gate, kept outside the
/// repository, is the same for every commit, and `verify --commit` reads it
/// from its file.
///
/// With `branches`, the gated branches are exactly those: whoever installs
/// the hook knows which branch they protect, while `refs/remotes/REMOTE/HEAD`
/// is a guess that a rename, an unset HEAD or a protected non-default branch
/// gets wrong.
///
/// The hook runs on every push, so it asks git once: one `git cat-file
/// --batch` answers everything about every pushed commit, receipts are read
/// as files, and nothing rebuilds a snapshot of the working tree, since the
/// pushed commits are what is judged. With the repository given
/// (`--repo-root`, `--git-common-dir`) that is the only git process.
pub(crate) fn pre_push(
    remote: Option<&str>,
    url: Option<&str>,
    contract: Option<&Path>,
    branches: &[String],
    share_branches: bool,
    remind: bool,
) -> ExitCode {
    const HOOK: &str = "pre-push";
    let branch_named = !branches.is_empty();
    let named = match named_branches(branches) {
        Ok(named) => named,
        Err(error) => {
            eprintln!("sykli hook {HOOK}: cannot evaluate: {error}");
            return ExitCode::from(CANNOT_EVALUATE);
        }
    };
    let mut input = String::new();
    let parsed = std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| error.to_string())
        .and_then(|_| updates(&input));
    let updates = match parsed {
        Ok(updates) => updates,
        Err(error) => {
            eprintln!("sykli hook {HOOK}: cannot read what is pushed: {error}");
            return ExitCode::from(CANNOT_EVALUATE);
        }
    };
    // Only a branch can be gated. A push of nothing else (tags, or the notes
    // this hook pushes itself before the branch moves, which runs it again)
    // passes at once, says nothing, and starts no git.
    if !updates
        .iter()
        .any(|update| update.remote_ref.starts_with("refs/heads/"))
    {
        return ExitCode::SUCCESS;
    }
    let repository = match enter_repository(HOOK) {
        Ok(repository) => repository,
        Err(code) => return code,
    };
    let gate = match contract.map(|contract| named_contract(HOOK, contract)) {
        Some(Ok(contract)) => {
            let outside = crate::outside_repository(&contract).is_some();
            Some((contract, outside))
        }
        Some(Err(code)) => return code,
        None => None,
    };
    let pushed = updates
        .iter()
        .filter(|update| !absent(&update.local_sha))
        .collect::<Vec<_>>();
    let head_target = if named.is_empty() {
        remote.and_then(|remote| remote_head(repository, remote))
    } else {
        None
    };
    let mut session = repository.session(Vec::new());
    let mut answers = match crate::ask_in(
        &mut session,
        questions(&pushed, remote, &gate, head_target.as_deref()),
    ) {
        Ok(answers) => answers,
        Err(error) => {
            eprintln!("sykli hook {HOOK}: cannot read what is pushed: {error}");
            return ExitCode::from(CANNOT_EVALUATE);
        }
    };
    let (defaults, chosen) = if named.is_empty() {
        let exists = head_target
            .as_deref()
            .is_some_and(|target| crate::answer(&answers, target).is_some());
        default_branches(remote, head_target.as_deref(), exists)
    } else {
        (named, Chosen::Known)
    };
    let named_remote = remote.unwrap_or("REMOTE");
    match &chosen {
        Chosen::Known => {}
        // Always said: what is gated changed without anyone choosing it.
        Chosen::Stale(target) => eprintln!(
            "sykli hook {HOOK}: refs/remotes/{named_remote}/HEAD names {target}, which does not exist \
             (the default branch was renamed or removed), so only main and master are gated; \
             name the default branch with: git remote set-head {named_remote} --auto, \
             or name the gated branches with --branch"
        ),
        Chosen::Unset => {
            if pushed.iter().any(|update| {
                update.remote_ref.starts_with("refs/heads/")
                    && !defaults.contains(&update.remote_ref)
            }) {
                eprintln!(
                    "sykli hook {HOOK}: {named_remote}'s default branch is unknown here, so only main and master are gated; \
                     name it with: git remote set-head {named_remote} --auto, or name the gated branches with --branch"
                );
            }
        }
    }
    // A branch pushed again after it was deleted is new on the remote, with
    // no tip to review against, so a deletion would take the gate off.
    if let Some(deleted) = updates
        .iter()
        .find(|update| absent(&update.local_sha) && defaults.contains(&update.remote_ref))
    {
        eprintln!(
            "sykli hook {HOOK}: refusing to delete {}: pushed again, it would be a new branch with \
             no tip to review against, so this push would take the gate off. To do that on \
             purpose, push with --no-verify",
            deleted.remote_ref
        );
        return ExitCode::from(REFUSED);
    }
    // A named contract outside the repository is the same for every commit:
    // read once, from its file.
    let outside_judged = match &gate {
        Some((contract, true)) => Some(crate::Judged::from_file(contract, true)),
        _ => None,
    };
    // First, what each gated ref needs, printing nothing; then one more
    // round of the same git process for the inputs each judged contract
    // declares; then the verdicts, in order, as the hook always gave them.
    // With `share`, a push to another branch is judged the same way, only to
    // find a receipt to share: it is never refused and asks for no review.
    let mut steps = Vec::new();
    let mut input_names = Vec::new();
    // The inputs of pushes to other branches (`--share`), read apart: what
    // cannot be read there leaves them nothing to share and stops no push.
    let mut offered_names = Vec::new();
    for update in pushed.into_iter().filter(|update| {
        defaults.contains(&update.remote_ref)
            || (share_branches && update.remote_ref.starts_with("refs/heads/"))
    }) {
        let gated = defaults.contains(&update.remote_ref);
        let sha = &update.local_sha;
        let named_gate = gate.as_ref().map(|(contract, _)| contract.clone());
        let Some(contract) = named_gate.or_else(|| contract_in(&answers, sha)) else {
            if !gated {
                eprintln!(
                    "sykli hook {HOOK}: {} to {}: nothing to share: it has no sykli.json or sykli.rs",
                    &sha[..sha.len().min(12)],
                    update.remote_ref
                );
                continue;
            }
            let before = remote_tip(&answers, update, remote);
            let tip = before
                .filter(|(_, asked)| contract_in(&answers, asked).is_some())
                .map(|(tip, _)| tip);
            steps.push(Step::Ungated { update, tip });
            continue;
        };
        let outside = matches!(gate, Some((_, true)));
        let inside = (!outside).then(|| crate::ContractNames::new(sha, &contract));
        // A named contract inside the worktree is read from the commit, as a
        // committed one is; one the commit does not carry can never verify.
        if gate.is_some()
            && !outside
            && !inside
                .as_ref()
                .and_then(|inside| inside.as_ref().ok())
                .is_some_and(|inside| inside.carried(&answers))
        {
            if gated {
                steps.push(Step::NotCarried { update, contract });
            } else {
                eprintln!(
                    "sykli hook {HOOK}: {} to {}: nothing to share: it does not carry the contract {}",
                    &sha[..sha.len().min(12)],
                    update.remote_ref,
                    contract.display()
                );
            }
            continue;
        }
        let at = crate::commit_from(sha, &answers);
        let owned = inside.map(|inside| {
            let id = at.as_ref().map_or(sha.as_str(), |at| at.id.as_str());
            inside.and_then(|inside| inside.judged(&answers, id))
        });
        let judged = match (&outside_judged, &owned) {
            (Some(judged), _) => judged.as_ref().ok(),
            (None, Some(owned)) => owned.as_ref().ok(),
            (None, None) => None,
        };
        if let (Some(judged), Ok(_)) = (judged, &at) {
            match crate::input_names(sha, &judged.contract) {
                Ok(names) if gated => input_names.extend(names),
                Ok(names) => offered_names.extend(names),
                // Only a gated push stops for what cannot be read; another
                // branch then has nothing to share.
                Err(error) if !gated => {
                    eprintln!(
                        "sykli hook {HOOK}: {} to {}: nothing to share: cannot list its inputs: {error}",
                        &sha[..sha.len().min(12)],
                        update.remote_ref
                    );
                    continue;
                }
                Err(error) => {
                    eprintln!("sykli hook {HOOK}: cannot read what is pushed: {error}");
                    return ExitCode::from(CANNOT_EVALUATE);
                }
            }
        }
        steps.push(Step::Judge {
            update,
            contract,
            outside,
            gated,
            at: Box::new(at),
            owned: Box::new(owned),
        });
    }
    let read =
        crate::ask_in_bounded(&mut session, input_names, crate::INPUT_BLOB_KEPT).and_then(|more| {
            answers.extend(more);
            // A third round, only for declared symbolic links: where they lead.
            let around = link_rounds(&steps, true, &outside_judged, &answers)?;
            if !around.is_empty() {
                answers.extend(crate::ask_in(&mut session, around)?);
            }
            session.finish()
        });
    if let Err(error) = read {
        eprintln!("sykli hook {HOOK}: cannot read what is pushed: {error}");
        return ExitCode::from(CANNOT_EVALUATE);
    }
    // The same rounds for pushes to other branches (`--share`), in a session
    // of their own once the gated ones are read: a failure here leaves those
    // pushes nothing to share, and never refuses anything.
    let offering = steps
        .iter()
        .any(|step| matches!(step, Step::Judge { gated: false, .. }));
    if offering {
        let mut extra = repository.session(Vec::new());
        let read = crate::ask_in_bounded(&mut extra, offered_names, crate::INPUT_BLOB_KEPT)
            .and_then(|more| {
                answers.extend(more);
                let around = link_rounds(&steps, false, &outside_judged, &answers)?;
                if !around.is_empty() {
                    answers.extend(crate::ask_in(&mut extra, around)?);
                }
                extra.finish()
            });
        if let Err(error) = read {
            for step in &steps {
                if let Step::Judge {
                    update,
                    gated: false,
                    ..
                } = step
                {
                    eprintln!(
                        "sykli hook {HOOK}: {} to {}: nothing to share: cannot read its inputs: {error}",
                        &update.local_sha[..update.local_sha.len().min(12)],
                        update.remote_ref
                    );
                }
            }
            steps.retain(|step| !matches!(step, Step::Judge { gated: false, .. }));
        }
    }
    let mut accepted = Vec::new();
    // Receipts of pushes to other branches (`share`): shared beside the gated
    // evidence, but nothing here ever refuses the push.
    let mut offered = Vec::new();
    for step in steps {
        let (update, contract, outside, gated, mut at, owned) = match step {
            Step::Ungated { update, tip } => {
                let short = &update.local_sha[..update.local_sha.len().min(12)];
                if let Some(tip) = tip {
                    eprintln!(
                        "sykli hook {HOOK}: refusing to push {short} to {}: it has no sykli.json or sykli.rs, but {} there does; \
                         this push would take the gate off. To do that on purpose, push with --no-verify",
                        update.remote_ref,
                        &tip[..tip.len().min(12)]
                    );
                    return ExitCode::from(REFUSED);
                }
                eprintln!(
                    "sykli hook {HOOK}: {short} has no sykli.json or sykli.rs, nor did {} before; not gated",
                    update.remote_ref
                );
                continue;
            }
            Step::NotCarried { update, contract } => {
                let short = &update.local_sha[..update.local_sha.len().min(12)];
                eprintln!(
                    "sykli hook {HOOK}: refusing to push {short} to {}: the contract {} is inside this \
                     worktree, but {short} does not carry it, so `verify --commit` cannot read it and no \
                     receipt can pass; keep the contract outside the worktree, or commit it",
                    update.remote_ref,
                    contract.display()
                );
                return ExitCode::from(REFUSED);
            }
            Step::Judge {
                update,
                contract,
                outside,
                gated,
                at,
                owned,
            } => (update, contract, outside, gated, *at, *owned),
        };
        let sha = &update.local_sha;
        let short = &sha[..sha.len().min(12)];
        let judged = match (&outside_judged, &owned) {
            (Some(judged), _) => judged.as_ref().map_err(String::as_str),
            (None, Some(owned)) => owned.as_ref().map_err(String::as_str),
            (None, None) => Err("no contract to judge by"),
        };
        if let (Ok(judged), Ok(at)) = (judged, at.as_mut()) {
            match crate::inputs_from(sha, &judged.contract, &answers) {
                Ok(inputs) => at.inputs = Some(inputs),
                Err(error) if !gated => {
                    eprintln!(
                        "sykli hook {HOOK}: {short} to {}: nothing to share: cannot read its inputs: {error}",
                        update.remote_ref
                    );
                    continue;
                }
                Err(error) => {
                    eprintln!("sykli hook {HOOK}: cannot read what is pushed: {error}");
                    return ExitCode::from(CANNOT_EVALUATE);
                }
            }
        }
        match receipt_for(at.as_ref().map_err(String::as_str), judged) {
            Ok((receipt, bytes)) => {
                eprintln!(
                    "sykli hook {HOOK}: {short} to {}: {} is a passing run of its tree",
                    update.remote_ref,
                    receipt.display()
                );
                // The commit's own tree, which reviews and shared receipts
                // are kept on (the receipt's leaves out a tracked `.sykli`).
                let tree = crate::answer(&answers, &format!("{sha}^{{tree}}"))
                    .map(|tree| tree.id.clone())
                    .or_else(|| at.as_ref().ok().map(|at| at.tree.clone()))
                    .unwrap_or_default();
                // Another branch asks for no review: only its receipt goes.
                if !gated {
                    offered.push(Accepted {
                        short: short.to_string(),
                        tree,
                        receipt: bytes,
                    });
                    continue;
                }
                #[cfg(unix)]
                {
                    // The tip's own workflow, which a push may not change on
                    // its own say; a contract outside the repository judges
                    // both alike.
                    let base_land = (!outside && !absent(&update.remote_sha)).then(|| {
                        // The tip's own contract: the one named, or the root
                        // contract the tip carries, which need not be the
                        // pushed commit's (a `sykli.rs` cannot be read).
                        let at_tip = match &gate {
                            Some(_) => Some(contract.clone()),
                            None => contract_in(&answers, &update.remote_sha),
                        };
                        match at_tip {
                            None => Ok(None),
                            Some(path) => crate::ContractNames::new(&update.remote_sha, &path)
                                .and_then(|names| names.land(&answers)),
                        }
                    });
                    if let Some(Err(error)) = &base_land {
                        eprintln!(
                            "sykli hook {HOOK}: the landing workflow of {} at {} cannot be read \
                             ({error}), so this push is taken to change it",
                            update.remote_ref,
                            short_id(&update.remote_sha)
                        );
                    }
                    let landing = Landing {
                        pushed: judged.ok().and_then(|judged| judged.contract.land.as_ref()),
                        base: match &base_land {
                            None => crate::land::Base::Same,
                            Some(Ok(land)) => crate::land::Base::Declared(land.as_ref()),
                            Some(Err(_)) => crate::land::Base::Unknown,
                        },
                        contract: &contract,
                    };
                    match landed(
                        repository,
                        update,
                        &tree,
                        &answers,
                        remote,
                        branch_named,
                        &landing,
                    ) {
                        Ok(Ok(said)) => {
                            for said in said {
                                eprintln!("sykli hook {HOOK}: {said}");
                            }
                        }
                        Ok(Err(missing)) => {
                            for refusal in missing {
                                eprintln!(
                                    "sykli hook {HOOK}: refusing to push {short} to {}: {refusal}",
                                    update.remote_ref
                                );
                            }
                            return ExitCode::from(REFUSED);
                        }
                        Err(error) => {
                            eprintln!(
                                "sykli hook {HOOK}: cannot judge the review or approval of {short}: {error}"
                            );
                            return ExitCode::from(CANNOT_EVALUATE);
                        }
                    }
                }
                accepted.push(Accepted {
                    short: short.to_string(),
                    tree,
                    receipt: bytes,
                });
            }
            Err(reason) if !gated => {
                eprintln!(
                    "sykli hook {HOOK}: {short} to {}: nothing to share: {reason}",
                    update.remote_ref
                );
            }
            Err(reason) => {
                eprintln!(
                    "sykli hook {HOOK}: refusing to push {short} to {}: {reason}",
                    update.remote_ref
                );
                let drifted = judged.as_ref().is_ok_and(|judged| judged.drifted());
                eprintln!(
                    "sykli hook {HOOK}: {}",
                    next_step(&contract, drifted, outside, short)
                );
                return ExitCode::from(REFUSED);
            }
        }
    }
    // Only once every ref is accepted: a refused push shares and keeps
    // nothing. The evidence reaches the remote before the branch moves, as
    // the review and the receipt the branch rests on; a branch does not move
    // without them, so a failure to share refuses the push.
    #[cfg(unix)]
    if !accepted.is_empty() {
        // Where git pushes: the URL it names, which is the push URL when the
        // remote fetches from elsewhere; the notes are taken in from there
        // too, or a push whose notes another place lacks would never pass.
        let Some(destination) = url.or(remote) else {
            eprintln!(
                "sykli hook {HOOK}: refusing the push: no remote is named (git names it when it \
                 runs this hook), so the receipt and the review cannot be shared"
            );
            return ExitCode::from(CANNOT_EVALUATE);
        };
        let remote = remote.unwrap_or(destination);
        // One push of this clone shares at a time: concurrent ones would
        // contend for the same notes refs. The lock is on the common git
        // directory itself, so nothing is written for it.
        let shared = crate::journal::Lease::alone_within(&repository.common_dir, SHARE_WAIT)
            .map_err(|error| format!("another push of this clone is sharing its evidence: {error}"))
            .and_then(|_alone| share(&repository.root, destination, &accepted, &SHARED));
        match shared {
            Ok(shared) => eprintln!(
                "sykli hook {HOOK}: shared {} with {remote} before the branch moves",
                shared.join(" and ")
            ),
            Err(error) => {
                eprintln!(
                    "sykli hook {HOOK}: refusing the push: the receipt and the review could not \
                     be shared with {remote}, and the branch does not move without them: {error}"
                );
                return ExitCode::from(CANNOT_EVALUATE);
            }
        }
    }
    // Receipts of pushes to other branches (`--share`) go after, and apart:
    // only receipt notes are pushed (a review this clone did not share stays
    // here), and nothing about them refuses the push or the gated evidence.
    #[cfg(unix)]
    if !offered.is_empty() {
        match url.or(remote) {
            None => eprintln!(
                "sykli hook {HOOK}: warning: no remote is named, so no receipt was shared; the push goes ahead"
            ),
            Some(destination) => {
                let remote = remote.unwrap_or(destination);
                let shared =
                    crate::journal::Lease::alone_within(&repository.common_dir, SHARE_WAIT)
                        .map_err(|error| {
                            format!("another push of this clone is sharing its evidence: {error}")
                        })
                        .and_then(|_alone| {
                            share(&repository.root, destination, &offered, &[RECEIPTS])
                        });
                match shared {
                    Ok(_) => {
                        for proven in &offered {
                            eprintln!(
                                "sykli hook {HOOK}: shared the receipt of {} with {remote}",
                                proven.short
                            );
                        }
                    }
                    Err(error) => eprintln!(
                        "sykli hook {HOOK}: warning: the receipt could not be shared with {remote} \
                         ({error}); the push goes ahead"
                    ),
                }
            }
        }
    }
    #[cfg(not(unix))]
    if !accepted.is_empty() {
        let _ = (branch_named, url);
        eprintln!(
            "sykli hook {HOOK}: on this platform a push is judged by its receipt alone: the \
             review it needs and the sharing of evidence run on Linux and macOS"
        );
    }
    #[cfg(not(unix))]
    if !offered.is_empty() {
        eprintln!(
            "sykli hook {HOOK}: --share does nothing on this platform: sharing receipts runs on \
             Linux and macOS, so no receipt was shared; the push goes ahead"
        );
    }
    // Keeping evidence is a convenience, never a reason to stop the push.
    // The hook runs before the remote answers, and `--dry-run` reaches it
    // indistinguishably, so this is evidence for the commit, not proof that
    // the commit reached the remote.
    for Accepted {
        short,
        receipt: bytes,
        ..
    } in accepted
    {
        match keep_evidence(&repository.common_dir, &bytes) {
            Ok(kept) => eprintln!(
                "sykli hook {HOOK}: kept {} as evidence for {short}",
                kept.display()
            ),
            Err(error) => eprintln!(
                "sykli hook {HOOK}: warning: the receipt was not kept as evidence ({error}); the push goes ahead"
            ),
        }
    }
    if remind {
        reminders(&updates);
    }
    ExitCode::SUCCESS
}

// Only after the last refusal point. No stdin, note pushes, deletions or
// refspec guesses. One short wait budget for the entire push.
fn reminders(updates: &[Update]) {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut seen = std::collections::BTreeSet::new();
    for update in updates {
        if absent(&update.local_sha) || !update.remote_ref.starts_with("refs/heads/") {
            continue;
        }
        let branch = if update.local_ref == "HEAD" {
            // Resolve HEAD in the bounded reminder, never in the gate.
            Some("HEAD")
        } else {
            update.local_ref.strip_prefix("refs/heads/")
        };
        let Some(branch) = branch else { continue };
        if !seen.insert((branch, &update.local_sha)) {
            continue;
        }
        if start.elapsed() >= Duration::from_secs(2) {
            eprintln!("sykli hook: stopped waiting for reminders");
            return;
        }
        let mut child = match Command::new("toimija")
            .args(["hook", "remind", "--", branch, &update.local_sha])
            .stdin(Stdio::null())
            .stdout(Stdio::from(std::io::stderr()))
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                eprintln!("sykli hook: reminders unavailable: {error}");
                return;
            }
        };
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        eprintln!("sykli hook: reminder unavailable ({status})");
                    }
                    break;
                }
                Ok(None) if start.elapsed() < Duration::from_secs(2) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    eprintln!("sykli hook: stopped waiting for reminders");
                    return;
                }
            }
        }
    }
}

/// Where accepted pushes' receipts are kept: `sykli/receipts/rcpt_<sha256 of
/// the receipt's bytes>.json` in the common git directory, the scheme of
/// `.sykli/receipts/`. A worktree's `.sykli/` goes when the worktree is
/// removed; this outlives it, and `verify --commit` reads nothing else.
///
/// Bounded like `.sykli/receipts/`: past the receipt budget
/// (`SYKLI_RECEIPT_BUDGET`, default 200, `0` keeps all) the oldest kept
/// receipts are removed, and so are temporary files an interrupted copy left.
/// Keeping a receipt again makes it the newest. Nothing is written through a
/// symbolic link. The directory confers no trust: whoever reads a receipt
/// from it must run `verify --commit` on it.
fn keep_evidence(common_dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let error = |what: &Path, error: std::io::Error| format!("{}: {error}", what.display());
    let mut directory = common_dir.to_path_buf();
    for part in ["sykli", "receipts"] {
        directory.push(part);
        ensure_directory(&directory, |path| std::fs::create_dir(path))?;
    }
    let hash = crate::sha256(bytes);
    let kept = directory.join(format!("rcpt_{hash}.json"));
    match std::fs::symlink_metadata(&kept) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!(
                "{} is a symbolic link; not writing through it",
                kept.display()
            ));
        }
        // Named by its content, so a file of that name already holds it. It
        // becomes the newest, so eviction cannot take the evidence for a
        // commit that was just pushed again.
        Ok(_) => {
            std::fs::File::options()
                .write(true)
                .open(&kept)
                .and_then(|file| file.set_modified(std::time::SystemTime::now()))
                .map_err(|e| error(&kept, e))?;
            prune_evidence(&directory, &kept);
            return Ok(kept);
        }
        Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => {}
        Err(other) => return Err(error(&kept, other)),
    }
    let temporary = directory.join(format!(".rcpt_{hash}.json.tmp-{}", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| std::io::Write::write_all(&mut file, bytes))
        .and_then(|_| std::fs::rename(&temporary, &kept));
    if let Err(failed) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(error(&kept, failed));
    }
    prune_evidence(&directory, &kept);
    Ok(kept)
}

/// A directory at `path`, never a symbolic link. Another push may create it
/// between the look and `create`; losing that race is fine, so the look is
/// repeated rather than the push's evidence dropped.
pub(crate) fn ensure_directory(
    path: &Path,
    create: impl Fn(&Path) -> std::io::Result<()>,
) -> Result<(), String> {
    for _ in 0..2 {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "{} is a symbolic link; not writing through it",
                    path.display()
                ));
            }
            Ok(meta) if meta.is_dir() => return Ok(()),
            Ok(_) => return Err(format!("{} is not a directory", path.display())),
            Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => match create(path) {
                Ok(()) => return Ok(()),
                Err(raced) if raced.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(failed) => return Err(format!("{}: {failed}", path.display())),
            },
            Err(other) => return Err(format!("{}: {other}", path.display())),
        }
    }
    Err(format!("{} keeps changing; not writing", path.display()))
}

/// How old a temporary copy must be before pruning takes it for one an
/// interrupted push left behind, rather than one a push is writing now.
const STALE_TEMPORARY: std::time::Duration = std::time::Duration::from_secs(600);

/// Drop the oldest kept receipts past the budget, never the one just kept,
/// and temporary copies older than STALE_TEMPORARY.
fn prune_evidence(directory: &Path, keep: &Path) {
    let budget = crate::receipt_budget();
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let mut kept = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(modified) = entry.metadata().ok().and_then(|meta| meta.modified().ok()) else {
            continue;
        };
        if name.starts_with(".rcpt_") && name.contains(".json.tmp-") {
            if now
                .duration_since(modified)
                .is_ok_and(|age| age > STALE_TEMPORARY)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        } else if name.starts_with("rcpt_") && name.ends_with(".json") {
            kept.push((modified, entry.path()));
        }
    }
    if budget == 0 || kept.len() <= budget {
        return;
    }
    kept.sort();
    let excess = kept.len() - budget;
    for (_, path) in kept
        .into_iter()
        .filter(|(_, path)| path != keep)
        .take(excess)
    {
        let _ = std::fs::remove_file(path);
    }
}

/// What `install` writes: the check lives in sykli, the hook only calls it.
/// The marker line is how a later install recognises its own file.
const MARKER: &str = "# Installed by `sykli hook install`; the check lives in sykli.";

fn script(name: &str, share: bool, remind: bool) -> String {
    let share = if share && name == "pre-push" {
        " --share"
    } else {
        ""
    };
    let remind = if remind && name == "pre-push" {
        " --remind"
    } else {
        ""
    };
    format!("#!/bin/sh\n{MARKER}\nexec sykli hook {name}{share}{remind} \"$@\"\n")
}

/// `sykli hook install`: thin hooks in the common git directory, so every
/// worktree of the repository shares them. `share` writes the pre-push hook
/// with `--share` (and selects that hook); either form of sykli's own script
/// is replaced by the other without `--force`.
pub(crate) fn install(
    pre_commit: bool,
    pre_push: bool,
    share: bool,
    force: bool,
    remind: bool,
) -> ExitCode {
    let pre_push = pre_push || share || remind;
    let names = match (pre_commit, pre_push) {
        (false, false) => vec!["pre-commit", "pre-push"],
        _ => [("pre-commit", pre_commit), ("pre-push", pre_push)]
            .into_iter()
            .filter_map(|(name, chosen)| chosen.then_some(name))
            .collect(),
    };
    let located =
        git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).and_then(|common| {
            let active = git(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"])?;
            Ok((PathBuf::from(common).join("hooks"), PathBuf::from(active)))
        });
    let (directory, active) = match located {
        Ok(found) => found,
        Err(_) => {
            eprintln!("sykli hook install: not inside a git repository");
            return ExitCode::from(CANNOT_EVALUATE);
        }
    };
    if active != directory {
        eprintln!(
            "sykli hook install: refusing: core.hooksPath sends git to {}, so hooks in {} would never run; \
             unset it, or call `sykli hook NAME \"$@\"` from the hooks there",
            active.display(),
            directory.display()
        );
        return ExitCode::from(REFUSED);
    }
    // Decide every hook before writing any, so a refusal changes nothing.
    let mut plan = Vec::new();
    for name in names {
        let path = directory.join(name);
        let wanted = script(name, share, remind);
        // Only sykli's exact script is its own: a file carrying the marker
        // with other lines has been edited, and is someone's work too.
        let state = match std::fs::read(&path) {
            Err(_) => "installed",
            Ok(existing) if existing == wanted.as_bytes() => "unchanged",
            Ok(existing)
                if [false, true].iter().any(|&s| {
                    [false, true]
                        .iter()
                        .any(|&r| existing == script(name, s, r).as_bytes())
                }) =>
            {
                "updated"
            }
            Ok(_) if force => "replaced",
            Ok(existing) => {
                let why = if String::from_utf8_lossy(&existing).contains(MARKER) {
                    "is a sykli hook that has been edited"
                } else {
                    "exists and sykli did not write it"
                };
                eprintln!(
                    "sykli hook install: refusing: {} {why}; pass --force to replace it (it is kept beside the new one)",
                    path.display()
                );
                return ExitCode::from(REFUSED);
            }
        };
        plan.push((path, wanted, state));
    }
    for (path, wanted, state) in plan {
        let kept = (state == "replaced").then(|| kept_aside(&path));
        let written = match (state, &kept) {
            ("unchanged", _) => Ok(()),
            (_, Some(kept)) => {
                std::fs::rename(&path, kept).and_then(|_| std::fs::write(&path, wanted))
            }
            _ => std::fs::create_dir_all(&directory).and_then(|_| std::fs::write(&path, wanted)),
        };
        if let Err(error) = written.and_then(|_| executable(&path)) {
            eprintln!(
                "sykli hook install: cannot write {}: {error}",
                path.display()
            );
            return ExitCode::from(CANNOT_EVALUATE);
        }
        match kept {
            Some(kept) => println!(
                "{state}: {} (the previous hook is kept at {})",
                path.display(),
                kept.display()
            ),
            None if state == "updated" => println!(
                "{state}: {} (--share: {share}, --remind: {remind})",
                path.display()
            ),
            None => println!("{state}: {}", path.display()),
        }
    }
    ExitCode::SUCCESS
}

/// Where a replaced hook is kept: `NAME.pre-sykli`, or with `.N` added when
/// that is taken, so an earlier copy is never overwritten.
fn kept_aside(path: &Path) -> PathBuf {
    let base = format!("{}.pre-sykli", path.display());
    std::iter::once(PathBuf::from(&base))
        .chain((1..).map(|n| PathBuf::from(format!("{base}.{n}"))))
        .find(|candidate| !candidate.exists())
        .expect("an unbounded sequence has a free name")
}

#[cfg(unix)]
fn executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Git for Windows runs hooks through its own `sh` without an executable bit.
#[cfg(not(unix))]
fn executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const TREE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const BLOB: &str = "cccccccccccccccccccccccccccccccccccccccc";
    const NOTES_REF: &str = "refs/notes/sykli/review";

    #[test]
    fn a_fanout_reorganisation_of_an_unchanged_note_is_not_a_clobber() {
        // The same note at a flat path in the fetched ref and at a fanout
        // path in the local ref: git reorganizing the notes tree as it
        // grows must not refuse publication (review finding 2026-12-29).
        let diff = format!(
            ":100644 000000 {BLOB} 0000000000000000000000000000000000000000 D\t{TREE}\n:000000 100644 0000000000000000000000000000000000000000 {BLOB} A\t{aa}/{rest}\n",
            aa = &TREE[..2],
            rest = &TREE[2..]
        );
        assert!(check_notes_diff(&diff, OTHER, NOTES_REF).is_ok());
    }

    #[test]
    fn a_deleted_remote_note_without_a_matching_addition_is_refused() {
        let diff =
            format!(":100644 000000 {BLOB} 0000000000000000000000000000000000000000 D\t{TREE}\n");
        assert!(check_notes_diff(&diff, OTHER, NOTES_REF).is_err());
        // ...unless the deletion is paired with the same note re-added at
        // another path with a DIFFERENT blob: that is a clobber.
        let diff = format!(
            ":100644 000000 {BLOB} 0000000000000000000000000000000000000000 D\t{TREE}\n:000000 100644 0000000000000000000000000000000000000000 dddddddddddddddddddddddddddddddddddddddd A\t{TREE}\n"
        );
        assert!(check_notes_diff(&diff, OTHER, NOTES_REF).is_err());
    }

    #[test]
    fn only_additions_and_the_reviewed_trees_modification_may_publish() {
        let head = TREE;
        let added =
            format!(":000000 100644 0000000000000000000000000000000000000000 {BLOB} A\t{OTHER}\n");
        assert!(check_notes_diff(&added, head, NOTES_REF).is_ok());
        let modified_head =
            format!(":100644 100644 {BLOB} dddddddddddddddddddddddddddddddddddddddd M\t{head}\n");
        assert!(check_notes_diff(&modified_head, head, NOTES_REF).is_ok());
        let modified_other =
            format!(":100644 100644 {BLOB} dddddddddddddddddddddddddddddddddddddddd M\t{OTHER}\n");
        assert!(check_notes_diff(&modified_other, head, NOTES_REF).is_err());
        // A rename or any unknown status refuses, even at the head tree.
        let renamed = format!(":100644 100644 {BLOB} {BLOB} R100\t{OTHER}\t{head}\n");
        assert!(check_notes_diff(&renamed, head, NOTES_REF).is_err());
        assert!(check_notes_diff("garbage\n", head, NOTES_REF).is_ok()); // no tab: not an entry
        let unreadable = format!(":100644 100644 {BLOB} M\t{OTHER}\n");
        assert!(check_notes_diff(&unreadable, head, NOTES_REF).is_err());
    }

    #[test]
    fn a_rereview_coinciding_with_a_fanout_change_is_not_a_clobber() {
        // The reviewed tree's note is replaced (new blob) while git
        // re-lays the tree out (new path): permitted, like a plain
        // modification of the reviewed tree (review finding 2026-12-29).
        let diff = format!(
            ":100644 000000 {BLOB} 0000000000000000000000000000000000000000 D\t{TREE}\n:000000 100644 0000000000000000000000000000000000000000 dddddddddddddddddddddddddddddddddddddddd A\t{aa}/{rest}\n",
            aa = &TREE[..2],
            rest = &TREE[2..]
        );
        assert!(check_notes_diff(&diff, TREE, NOTES_REF).is_ok());
        // But a deletion of the reviewed tree's note with no addition at
        // all still refuses: the local write guarantees an addition, so
        // its absence means something is wrong.
        let diff =
            format!(":100644 000000 {BLOB} 0000000000000000000000000000000000000000 D\t{TREE}\n");
        assert!(check_notes_diff(&diff, TREE, NOTES_REF).is_err());
    }

    #[test]
    fn pre_push_refuses_malformed_object_ids() {
        let zero = "0".repeat(40);
        for bad in [
            "aaaaaa€aaaaaa",
            "abc",
            "",
            "HEAD",
            "gggggggggggggggggggggggggggggggggggggggg",
        ] {
            for (local, remote) in [(bad, zero.as_str()), (zero.as_str(), bad)] {
                let line = format!("refs/heads/main {local} refs/heads/main {remote}");
                assert!(updates(&line).is_err(), "accepted {line:?}");
            }
        }
        for length in [40, 64] {
            let id = "a".repeat(length);
            let zero = "0".repeat(length);
            assert!(updates(&format!("refs/heads/main {id} refs/heads/main {zero}")).is_ok());
            assert!(updates(&format!("(delete) {zero} refs/heads/main {id}")).is_ok());
        }
    }

    /// The losing side of two first pushes: the directory is missing when
    /// looked at and present when created. Losing that race is fine.
    #[test]
    fn a_directory_created_by_a_concurrent_push_is_used_not_refused() {
        let root = std::env::temp_dir().join(format!(
            "sykli-hook-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let directory = root.join("sykli");
        let other_push_first = |path: &Path| {
            std::fs::create_dir(path).unwrap();
            std::fs::create_dir(path)
        };
        assert_eq!(ensure_directory(&directory, other_push_first), Ok(()));
        assert!(directory.is_dir());
        // Still never through a symbolic link, however it appeared.
        let linked = root.join("linked");
        let other_links = |path: &Path| {
            std::os::unix::fs::symlink(&root, path).unwrap();
            std::fs::create_dir(path)
        };
        assert!(ensure_directory(&linked, other_links).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
