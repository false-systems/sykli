//! One explicit pass over trusted clones. No pushes, approvals or merges
//! into an existing user branch. Remember only a completed judgement.
use crate::{
    journal::Lease,
    repo,
    review::{git, git_identity},
    sha256,
};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    number: u64,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    is_draft: bool,
    is_cross_repository: bool,
}

#[derive(Default, Deserialize, Serialize)]
struct Record {
    // When this PR last used one of the pass's turns, even without a verdict.
    tried: u128,
    // Last tip placed in our worktree. A different tip is someone else's work.
    tip: Option<String>,
    verdict: Option<(String, String)>,
}

struct Job {
    root: PathBuf,
    pr: Pull,
    key: String,
    record: Record,
}

fn output(cmd: &mut Command) -> Result<String> {
    let result = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot start {:?}: {e}", cmd.get_program()))?;
    if !result.status.success() {
        return Err(format!(
            "{:?} failed ({})",
            cmd.get_program(),
            result.status
        ));
    }
    String::from_utf8(result.stdout).map_err(|e| e.to_string())
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("new");
    fs::write(&tmp, bytes).map_err(io)?;
    fs::rename(tmp, path).map_err(io)
}

fn ref_id(root: &Path, name: &str) -> Result<String> {
    if !repo::branch_name(name) {
        return Err("invalid branch name".into());
    }
    git_identity(
        root,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{name}"),
        ],
    )
}

fn queue(root: &Path, state: &Path, drafts: bool, jobs: &mut Vec<Job>) -> Result<()> {
    let root = PathBuf::from(git_identity(root, &["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .map_err(io)?;
    let listing = output(Command::new("gh").current_dir(&root).args([
        "pr",
        "list",
        "--state",
        "open",
        "--limit",
        "100",
        "--json",
        "number,headRefName,headRefOid,baseRefName,isDraft,isCrossRepository",
    ]))?;
    let mut pulls: Vec<Pull> =
        serde_json::from_str(&listing).map_err(|e| format!("cannot read PRs: {e}"))?;
    let capped = pulls.len() >= 100;
    pulls.retain(|pr| !pr.is_cross_repository && (drafts || !pr.is_draft));
    // A clone's fetch refspec may ignore the target and leave a stale
    // tracking ref behind. Fetch exactly the listed pairs in one request.
    let mut specs = std::collections::BTreeSet::new();
    for pr in &pulls {
        for name in [&pr.head_ref_name, &pr.base_ref_name] {
            if !repo::branch_name(name) {
                return Err("invalid PR branch name".into());
            }
            specs.insert(format!("+refs/heads/{name}:refs/remotes/origin/{name}"));
        }
    }
    if !specs.is_empty() {
        let mut args = vec!["fetch", "-q", "--no-tags", "--refmap=", "origin"];
        args.extend(specs.iter().map(String::as_str));
        git(&root, &args)?;
    }
    for pr in pulls {
        let key = format!(
            "{}-{}",
            &sha256(root.as_os_str().as_encoded_bytes())[..16],
            pr.number
        );
        if jobs.iter().any(|j| j.key == key) {
            continue;
        }
        let record = match fs::read(state.join(&key)) {
            Ok(data) => serde_json::from_slice(&data)
                .map_err(|e| format!("invalid state for {key}: {e}"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Record::default(),
            Err(e) => return Err(io(e)),
        };
        jobs.push(Job {
            root: root.clone(),
            pr,
            key,
            record,
        });
    }
    if capped {
        return Err("only the first 100 open PRs were listed".into());
    }
    Ok(())
}

#[derive(Deserialize)]
struct Sessions {
    sessions: Vec<Session>,
    #[serde(default)]
    elsewhere: Vec<Session>,
}
#[derive(Deserialize)]
struct Session {
    branch: Option<String>,
    work: Option<String>,
}

fn available(root: &Path, branches: &[&str]) -> Result<()> {
    let raw = output(
        Command::new("toimija")
            .current_dir(root)
            .args(["sessions", "--json"]),
    )?;
    let list: Sessions =
        serde_json::from_str(&raw).map_err(|e| format!("cannot read sessions: {e}"))?;
    if list.sessions.iter().chain(&list.elsewhere).any(|s| {
        s.work
            .as_ref()
            .or(s.branch.as_ref())
            .is_some_and(|b| branches.contains(&b.as_str()))
    }) {
        return Err("a session is working on this branch".into());
    }
    Ok(())
}

// Construct the candidate without touching the caller's index or merging
// anything into a checked-out branch. A conflict is a result, not a run.
fn candidate(root: &Path, head: &str, base: &str) -> Result<std::result::Result<String, String>> {
    if git_identity(root, &["merge-base", head, base])? == base {
        return Ok(Ok(head.into()));
    }
    let merge = crate::child::output_bounded(
        Command::new("git").current_dir(root).args([
            "merge-tree",
            "--write-tree",
            "--name-only",
            head,
            base,
        ]),
        "git",
    )?;
    let message = String::from_utf8_lossy(&merge.stdout);
    let mut lines = message.lines();
    let tree = lines
        .next()
        .ok_or("cannot compute merge tree (Git 2.38+ required)")?;
    if merge.status.code() == Some(1) {
        let paths = lines
            .take_while(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if !paths.is_empty() {
            return Ok(Err(format!("conflicts in {paths}")));
        }
    }
    if !merge.status.success() {
        return Err("cannot compute merge tree".into());
    }
    Ok(Ok(git_identity(
        root,
        &[
            "commit-tree",
            tree,
            "-p",
            head,
            "-p",
            base,
            "-m",
            "Local candidate for sykli tend",
        ],
    )?))
}

fn worktree(
    root: &Path,
    tree: &Path,
    name: &str,
    tip: &str,
    previous: &mut Option<String>,
) -> Result<()> {
    let clean = |expected: Option<&str>| -> Result<()> {
        let common = |dir| {
            git_identity(
                dir,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
        };
        if tree.is_symlink()
            || common(tree)? != common(root)?
            || git_identity(tree, &["rev-parse", "--show-toplevel"])? != tree.to_string_lossy()
            || git_identity(tree, &["symbolic-ref", "HEAD"])? != format!("refs/heads/{name}")
            || Some(git_identity(tree, &["rev-parse", "HEAD"])?.as_str()) != expected
            || crate::review::uncommitted(tree)?
        {
            return Err(format!(
                "{} changed or is not our clean worktree; left alone",
                tree.display()
            ));
        }
        Ok(())
    };
    let checkout = if !tree.try_exists().map_err(io)? {
        git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                name,
                tree.to_str().ok_or("non-UTF8 state path")?,
                tip,
            ],
        )
    } else {
        clean(previous.as_deref())?;
        // Never delete files to make a checkout succeed, including ignored ones.
        git(
            tree,
            &["checkout", "--no-overwrite-ignore", "-q", "-B", name, tip],
        )
    };
    // A post-checkout hook can fail after HEAD moves. Keep the error,
    // but remember our tip if and only if checkout actually finished.
    let checked = clean(Some(tip));
    if checked.is_ok() {
        *previous = Some(tip.to_owned());
    }
    checkout?;
    checked
}

fn logged(cmd: &mut Command, tree: &Path, log: &File) -> Result<std::process::ExitStatus> {
    cmd.current_dir(tree)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(io)?)
        .stderr(log.try_clone().map_err(io)?)
        .status()
        .map_err(io)
}

impl Job {
    fn check(&mut self, state: &Path, trees: &Path, left: &mut usize) -> Result<String> {
        let Self {
            root,
            pr,
            key,
            record,
        } = self;
        let head = &pr.head_ref_oid;
        let target = &pr.base_ref_name;
        // GitHub may still quote the previous target commit after a push.
        let base = &ref_id(root, target)?;
        let branch = &pr.head_ref_name;
        let pair = format!("{branch}\n{head}\n{target}\n{base}");
        let name = format!("tend/{key}");
        let verify_refs = || {
            if ref_id(root, branch)? != *head || ref_id(root, target)? != *base {
                return Err("PR changed or origin refs unavailable".to_string());
            }
            Ok(())
        };
        verify_refs()?;
        if let Some((previous, verdict)) = &record.verdict {
            if previous == &pair {
                return Ok(format!("{verdict} (as judged before; nothing moved)"));
            }
        }
        if *left == 0 {
            return Err("pass limit reached".into());
        }
        available(root, &[branch, &name])?;
        let tip = match candidate(root, head, base)? {
            Ok(tip) => tip,
            Err(reason) => {
                record.verdict = Some((pair, reason.clone()));
                return Ok(reason);
            }
        };
        let tree = trees.join(key.as_str());
        worktree(root, &tree, &name, &tip, &mut record.tip)?;
        record.verdict = None;
        // The pass persists the new tip even when setup fails below.
        git(&tree, &["check-ignore", "-q", ".toimija/sessions/x"])
            .map_err(|_| "review requires /.toimija/* in .gitignore".to_string())?;
        record.tried = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        save(
            &state.join(key.as_str()),
            &serde_json::to_vec(record).map_err(|e| e.to_string())?,
        )?;
        *left -= 1;
        let exe = env::current_exe().map_err(io)?;
        let log_path = state.join(format!("{key}.log"));
        let log = File::create(&log_path).map_err(io)?;
        let proof = logged(Command::new(&exe).args(["run", "sykli.json"]), &tree, &log)?;
        let verdict = if proof.success() {
            // Notes belong to the clone, not just this worktree. A
            // different base needs an explicit decision to replace one.
            let tree_id = git_identity(&tree, &["rev-parse", &format!("{tip}^{{tree}}")])?;
            if crate::review::read_record(&tree, &tree_id)?.is_some_and(|r| r.base != *base) {
                return Err("existing review on a different base; left it intact".into());
            }
            let review = logged(
                Command::new("toimija")
                    .env("SYKLI_TEND_CREATE_ONLY", "1")
                    .args([
                        "run",
                        "--name",
                        "tend",
                        "--role",
                        "reviewer",
                        "--intent",
                        "tend: review this PR against its base",
                        "--",
                    ])
                    .arg(&exe)
                    .args(["review", "--branch", target]),
                &tree,
                &log,
            )?;
            if !matches!(review.code(), Some(0 | 1)) {
                return Err(format!("no review; see {}", log_path.display()));
            }
            Some(review)
        } else {
            None
        };
        verify_refs()?;
        if git_identity(&tree, &["rev-parse", "HEAD"])? != tip || crate::review::uncommitted(&tree)?
        {
            return Err("checkout changed during the checks".into());
        }
        let status = output(
            Command::new(&exe)
                .args(["status", "--json", "--branch", target])
                .current_dir(&tree),
        )?;
        let status: serde_json::Value = serde_json::from_str(&status).map_err(|e| e.to_string())?;
        if status["base"]["commit"] != *base {
            return Err("target moved during status".into());
        }
        let row = status["branches"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row["branch"] == name && row["commit"] == tip)
            })
            .ok_or("no status for the checked commit")?;
        let proof_name = row["proof"].as_str().unwrap_or("unknown");
        let review_name = row["review"].as_str().unwrap_or("none");
        let judged = match (proof_name, verdict) {
            ("failed", None) => proof.code() == Some(1),
            ("proven", Some(code)) => matches!(
                (review_name, code.code()),
                ("fine" | "look" | "overruled", Some(0)) | ("blocking", Some(1))
            ),
            _ => false,
        };
        if !judged {
            return Err(format!(
                "no confirmed judgement; see {}",
                log_path.display()
            ));
        }
        let person = row["land"]["approval"].as_str().unwrap_or("unknown");
        let holds = if &tip == head {
            format!("holds {target}")
        } else {
            format!("needs {target} merged in (judged as merged, locally)")
        };
        let verdict = format!(
            "proof {proof_name}, review {review_name}, person {person}; {holds}; log: {}",
            log_path.display()
        );
        record.verdict = Some((pair, verdict.clone()));
        Ok(verdict)
    }
}

fn setting(key: &str, xdg: &str, default: &str, tail: &str) -> Result<PathBuf> {
    let var = |name: &str| {
        env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = var(key) {
        return Ok(path);
    }
    let home = var(xdg)
        .or_else(|| var("HOME").map(|p| p.join(default)))
        .ok_or_else(|| format!("set {key}"))?;
    Ok(home.join(tail))
}

// Both tend modes address clones by path. Git location variables inherited
// from a hook must not redirect a read, fetch or event into another clone.
fn check_environment() -> Result<()> {
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        if env::var_os(key).is_some() {
            return Err(format!("unset {key} before checking other clones"));
        }
    }
    Ok(())
}

fn pass(mut repositories: Vec<PathBuf>, mut left: usize, drafts: bool) -> Result<u8> {
    if repositories.is_empty() {
        let path = setting(
            "TEND_REPOS_FILE",
            "XDG_CONFIG_HOME",
            ".config",
            "sykli-tend/repos",
        )?;
        let file = fs::read_to_string(&path).map_err(|e| {
            format!(
                "name trusted clones or list them in {}: {e}",
                path.display()
            )
        })?;
        for line in file
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let repo = PathBuf::from(line);
            if !repo.is_absolute() {
                return Err(format!("expected absolute paths in {}", path.display()));
            }
            repositories.push(repo);
        }
        if repositories.is_empty() {
            return Err("no repositories listed".into());
        }
    }
    check_environment()?;
    let state = setting(
        "TEND_STATE_DIR",
        "XDG_STATE_HOME",
        ".local/state",
        "sykli-tend",
    )?
    .join("builtin");
    let trees = env::var_os("TEND_WORKTREES")
        .filter(|p| !p.is_empty())
        .map_or_else(|| state.join("worktrees"), PathBuf::from);
    fs::create_dir_all(&state).map_err(io)?;
    let _lease = match Lease::acquire(&state) {
        Ok(lock) => lock,
        Err(e) if e.starts_with("lease-busy:") => {
            eprintln!("sykli tend: another pass is running");
            return Ok(75);
        }
        Err(e) => return Err(e),
    };
    fs::create_dir_all(&trees).map_err(io)?;
    let trees = trees.canonicalize().map_err(io)?;
    let mut report = String::new();
    let mut partial = false;
    let mut jobs = Vec::new();
    for root in repositories {
        let start = jobs.len();
        match queue(&root, &state, drafts, &mut jobs) {
            Err(e) => {
                partial = true;
                report.push_str(&format!("{}: {e}\n", root.display()));
            }
            Ok(()) if jobs.len() == start => report.push_str(&format!(
                "{}: no open pull request to judge\n",
                root.display()
            )),
            _ => {}
        }
    }
    jobs.sort_by_key(|j| (j.record.tried, j.pr.number));
    for mut job in jobs {
        let result = job.check(&state, &trees, &mut left);
        let verdict = result.unwrap_or_else(|e| {
            partial = true;
            format!("not judged: {e}")
        });
        report.push_str(&format!(
            "{}#{}  {}: {verdict}\n",
            job.root.display(),
            job.pr.number,
            job.pr.head_ref_name
        ));
        save(
            &state.join(&job.key),
            &serde_json::to_vec(&job.record).map_err(|e| e.to_string())?,
        )?;
    }
    save(&state.join("report"), report.as_bytes())?;
    print!("{report}");
    Ok(if partial { 4 } else { 0 })
}

/// Explicit observation only. Do not select candidates, start agents, push,
/// or use whichever repository gh might otherwise infer from the directory.
pub(super) fn observe(repositories: &[PathBuf], number: u64) -> ExitCode {
    let [root] = repositories else {
        eprintln!("sykli tend --merged needs one local GitHub clone");
        return ExitCode::from(2);
    };
    match observe_merge(root, number) {
        Ok(commit) => {
            println!("sykli tend: confirmed PR #{number} merged at {commit}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("sykli tend: incomplete evidence for PR #{number}: {why}");
            ExitCode::from(4)
        }
    }
}

fn github_origin(url: &str) -> Option<(&str, &str)> {
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))?
    .trim_end_matches('/');
    let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    [owner, name]
        .iter()
        .all(|s| {
            !s.is_empty()
                && *s != "."
                && *s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
        .then_some((owner, name))
}

/// One GitHub response binds the merged result and target branch tip to
/// the same PR and repository. No user-controlled query or shell fragments.
fn observe_merge(root: &Path, number: u64) -> Result<String> {
    check_environment()?;
    let url = git_identity(root, &["config", "--get", "remote.origin.url"])?;
    let (owner, name) = github_origin(&url).ok_or("origin is not a supported GitHub URL")?;
    let query = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){nameWithOwner pullRequest(number:$number){number merged mergeCommit{oid} baseRefName baseRef{name target{oid}}}}}";
    let raw = output(Command::new("gh").current_dir(root).args([
        "api",
        "--hostname",
        "github.com",
        "graphql",
        "-f",
        &format!("query={query}"),
        "-f",
        &format!("owner={owner}"),
        "-f",
        &format!("name={name}"),
        "-F",
        &format!("number={number}"),
    ]))?;
    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|_| "invalid GitHub response")?;
    let repo = &value["data"]["repository"];
    let full_name = format!("{owner}/{name}");
    let pr = &repo["pullRequest"];
    if value.get("errors").is_some()
        || !repo["nameWithOwner"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(&full_name))
        || pr["number"] != number
        || pr["merged"] != true
    {
        return Err("GitHub did not confirm this PR was merged".into());
    }
    let target = &pr["baseRef"];
    let branch = pr["baseRefName"]
        .as_str()
        .filter(|s| repo::branch_name(s) && target["name"] == *s)
        .ok_or("missing or inconsistent GitHub target branch")?;
    fn oid(value: &serde_json::Value) -> Result<&str> {
        value
            .as_str()
            .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| "missing or invalid GitHub commit".into())
    }
    let commit = oid(&pr["mergeCommit"]["oid"])?;
    let tip = oid(&target["target"]["oid"])?;
    // Fetch the precise observed tip without moving tracking branches,
    // changing FETCH_HEAD, or relying on a stale origin/<branch>.
    git(
        root,
        &[
            "fetch",
            "-q",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--refmap=",
            "origin",
            tip,
        ],
    )?;
    git(
        root,
        &[
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            commit,
            tip,
        ],
    )
    .map_err(|_| "the merge commit could not be confirmed in the target history")?;
    crate::occurrence::land_merged(root, &full_name, number, branch, commit)?;
    Ok(commit.to_owned())
}

pub(super) fn run(repositories: Vec<PathBuf>, max: Option<usize>, drafts: bool) -> ExitCode {
    let max = match max {
        Some(n) => n,
        None => match env::var("TEND_MAX").unwrap_or_else(|_| "2".into()).parse() {
            Ok(n) => n,
            Err(_) => {
                eprintln!("sykli tend: TEND_MAX must be a non-negative number");
                return ExitCode::from(2);
            }
        },
    };
    match pass(
        repositories,
        max,
        drafts || env::var("TEND_DRAFTS").as_deref() == Ok("1"),
    ) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("sykli tend: {e}");
            ExitCode::from(1)
        }
    }
}
