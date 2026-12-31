//! The git processes sykli starts, counted. Every git process writes one
//! `"event":"start"` line to `GIT_TRACE2_EVENT`, so a count is the cost of a
//! command in git processes. A process git starts itself (the remote's end
//! of a fetch or a push, here a local one) names its parent's session before
//! a slash in its `sid`; that is git's cost of a fetch or push, which varies
//! with git's version, and is not counted. A hook runs on every push: sykli
//! finds out what it needs from git once and passes it down, and a caller
//! that already knows the repository can say so (`--repo-root`,
//! `--git-common-dir`) and spare the discovery.

#[path = "support/stdio.rs"]
mod stdio;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

// The git commands each command starts, exactly: their number is the
// budget, and their names show the count measured something.

/// `git rev-parse` once to find the repository, the inventory for the
/// undeclared-file checks, the subject's tree from one `cat-file --batch`,
/// and the working-tree snapshot (`read-tree`, `add`, `write-tree`).
const RUN: &[&str] = &[
    "rev-parse",
    "ls-files",
    "cat-file",
    "read-tree",
    "add",
    "write-tree",
];
/// The same with the repository given: no discovery.
const RUN_GIVEN: &[&str] = &["ls-files", "cat-file", "read-tree", "add", "write-tree"];
/// Discovery and one `cat-file --batch` for the commit.
const VERIFY_COMMIT: &[&str] = &["rev-parse", "cat-file"];
const VERIFY_COMMIT_GIVEN: &[&str] = &["cat-file"];
/// Discovery and one `cat-file --batch` for every pushed commit.
const PRE_PUSH: &[&str] = &["rev-parse", "cat-file"];
const PRE_PUSH_GIVEN: &[&str] = &["cat-file"];
/// What an accepted push to a gated branch adds, sharing its receipt before
/// the branch moves: the note on the tree (`hash-object`, `notes add`), the
/// remote's notes (`fetch`), which notes refs this clone then holds
/// (`for-each-ref`), and the push of them. Linux and macOS only: elsewhere
/// a push is judged by its receipt alone, and nothing is shared.
const SHARE: &[&str] = if cfg!(unix) {
    &["hash-object", "notes", "fetch", "for-each-ref", "push"]
} else {
    &[]
};
/// The same once the remote holds notes this clone holds too: their merge.
const SHARE_AGAIN: &[&str] = if cfg!(unix) {
    &[
        "hash-object",
        "notes",
        "fetch",
        "for-each-ref",
        "notes",
        "push",
    ]
} else {
    &[]
};
/// What a push that replaces a tip adds before that, for the review: whether
/// the tip is an ancestor (`merge-base`) and the review kept for the tree
/// (`notes show`).
#[cfg(unix)]
const REVIEWED: &[&str] = &["merge-base", "notes"];

fn and<'a>(first: &[&'a str], then: &[&'a str]) -> Vec<&'a str> {
    first.iter().chain(then).copied().collect()
}
/// `validate` refuses what `run` refuses before any task, so it lists the
/// inventory once, after discovery (none with the repository given).
const VALIDATE: &[&str] = &["rev-parse", "ls-files"];
const VALIDATE_GIVEN: &[&str] = &["ls-files"];
/// `init` finds the repository and lists it once, for what it declares and
/// for the judgement of the contract it would write.
const INIT: &[&str] = &["rev-parse", "ls-files"];

const ZEROS: &str = "0000000000000000000000000000000000000000";

/// The task reads one root file and two files in a folder, so the
/// undeclared-sibling check has a folder to inspect.
const CONTRACT: &str = r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"test \"$(cat file.txt)\" = one","inputs":["file.txt","src/a.txt","src/b.txt"]}]}"#;

struct Scratch {
    base: PathBuf,
    repo: PathBuf,
    config: PathBuf,
    traces: AtomicUsize,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("sykli-git-calls-{name}-{nonce}"));
        let repo = base.join("repo");
        let config = base.join("config");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::create_dir_all(&config).unwrap();
        fs::write(base.join("empty-gitconfig"), "").unwrap();
        fs::write(repo.join("file.txt"), "one\n").unwrap();
        fs::write(repo.join("src/a.txt"), "a\n").unwrap();
        fs::write(repo.join("src/b.txt"), "b\n").unwrap();
        let scratch = Scratch {
            base,
            repo,
            config,
            traces: AtomicUsize::new(0),
        };
        scratch.git(&["init", "--quiet", "--initial-branch=main"]);
        fs::write(scratch.repo.join(".git/info/exclude"), ".sykli/\n").unwrap();
        // The remote an accepted push shares its receipt with, and the
        // identity git writes that note as.
        scratch.git(&["config", "user.name", "t"]);
        scratch.git(&["config", "user.email", "t@t"]);
        let origin = scratch.base.join("origin.git");
        scratch.git(&["init", "--quiet", "--bare", origin.to_str().unwrap()]);
        scratch.git(&["remote", "add", "origin", origin.to_str().unwrap()]);
        scratch.commit("fixture");
        scratch
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--no-verify", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Where `origin` is, as git hands it to the pre-push hook.
    fn origin_url(&self) -> String {
        self.base.join("origin.git").to_str().unwrap().to_string()
    }

    /// What a caller that already asked git passes: `--repo-root` and
    /// `--git-common-dir`, as `git rev-parse --path-format=absolute` gives them.
    fn facts(&self) -> Vec<String> {
        let answer = self.git(&[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ]);
        let mut lines = answer.lines();
        vec![
            "--repo-root".into(),
            lines.next().unwrap().into(),
            "--git-common-dir".into(),
            lines.next().unwrap().into(),
        ]
    }

    /// Run sykli with `GIT_TRACE2_EVENT` pointed at a fresh file, and count
    /// the git processes it started. The global git config is an empty file,
    /// so nothing configured on this machine starts processes of its own.
    fn counted(&self, args: &[&str], stdin: Option<&str>) -> (Output, Vec<String>) {
        self.counted_in(&self.repo, args, stdin)
    }

    /// `counted`, with sykli started in `directory`.
    fn counted_in(
        &self,
        directory: &Path,
        args: &[&str],
        stdin: Option<&str>,
    ) -> (Output, Vec<String>) {
        let trace = self.base.join(format!(
            "trace-{}.json",
            self.traces.fetch_add(1, Ordering::SeqCst)
        ));
        let out = stdio::output(
            Command::new(env!("CARGO_BIN_EXE_sykli"))
                .args(args)
                .current_dir(directory)
                .env("GIT_TRACE2_EVENT", &trace)
                .env("GIT_CONFIG_GLOBAL", self.base.join("empty-gitconfig"))
                .env("XDG_STATE_HOME", self.base.join("state")),
            stdin.unwrap_or_default().as_bytes(),
        )
        .unwrap();
        (out, started(&trace))
    }

    /// Run sykli traced, and say whether it started any git process at all.
    #[cfg(unix)]
    fn uncounted(&self, args: &[&str]) -> (Output, bool) {
        let trace = self.base.join(format!(
            "trace-{}.json",
            self.traces.fetch_add(1, Ordering::SeqCst)
        ));
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(&self.repo)
            .env("GIT_TRACE2_EVENT", &trace)
            .env("GIT_CONFIG_GLOBAL", self.base.join("empty-gitconfig"))
            .env("XDG_STATE_HOME", self.base.join("state"))
            .output()
            .unwrap();
        (out, trace.exists())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The git commands a trace records starting (`"event":"start"`), by
/// name: the first word of each argv after git's own options. A trace that
/// is missing or records nothing fails, because counting nothing would
/// prove nothing: every command measured here starts git at least once.
fn started(trace: &Path) -> Vec<String> {
    let text = fs::read_to_string(trace).unwrap_or_else(|error| {
        panic!("no GIT_TRACE2_EVENT trace at {}: {error}", trace.display())
    });
    let commands = text
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["event"] == "start")
        // What sykli started, not what git started on its own.
        .filter(|event| event["sid"].as_str().is_some_and(|sid| !sid.contains('/')))
        .map(|event| {
            let argv = event["argv"].as_array().cloned().unwrap_or_default();
            let mut words = argv.iter().skip(1).filter_map(|word| word.as_str());
            while let Some(word) = words.next() {
                match word {
                    "-C" | "-c" => {
                        words.next();
                    }
                    option if option.starts_with('-') => {}
                    command => return command.to_string(),
                }
            }
            String::new()
        })
        .collect::<Vec<_>>();
    assert!(
        !commands.is_empty(),
        "the trace at {} records no git process",
        trace.display()
    );
    commands
}

/// Assert a command's exit code and that it started exactly the expected git
/// commands: no more (the budget), no fewer, and these (the count measured
/// what it claims to).
fn within(label: &str, (out, started): (Output, Vec<String>), code: i32, expected: &[&str]) {
    assert_eq!(
        out.status.code(),
        Some(code),
        "{label}: {}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let mut started = started;
    started.sort();
    let mut expected = expected.to_vec();
    expected.sort();
    assert_eq!(started, expected, "{label}: the git processes started");
}

fn with<'a>(args: &[&'a str], facts: &'a [String]) -> Vec<&'a str> {
    let mut all = args.to_vec();
    all.extend(facts.iter().map(String::as_str));
    all
}

#[test]
fn validate_stays_within_its_git_budget() {
    let scratch = Scratch::new("validate");
    let contract = scratch.config.join("sykli.json");
    fs::write(&contract, CONTRACT).unwrap();
    let contract = contract.to_str().unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", contract])
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    within(
        "validate",
        scratch.counted(&["validate", contract], None),
        0,
        VALIDATE,
    );
    within(
        "validate (given)",
        scratch.counted(&with(&["validate", contract], &scratch.facts()), None),
        0,
        VALIDATE_GIVEN,
    );
}

/// `init` lists the repository once, and judges the contract it would write
/// from that same listing (`validate` and `run`'s refusal): no git process
/// beyond discovery and the one listing, where it writes and where it
/// refuses.
#[test]
fn init_judges_its_contract_within_its_git_budget() {
    let scratch = Scratch::new("init");
    fs::write(
        scratch.repo.join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(scratch.repo.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
    fs::create_dir_all(scratch.repo.join("app/src")).unwrap();
    fs::write(
        scratch.repo.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(scratch.repo.join("app/src/main.rs"), "fn main() {}\n").unwrap();
    scratch.commit("crates");
    within(
        "init",
        scratch.counted(&["init", "--no-lock"], None),
        0,
        INIT,
    );
    // In a subdirectory, `src/lib.rs` above it refuses the contract.
    within(
        "init (refused in a subdirectory)",
        scratch.counted_in(&scratch.repo.join("app"), &["init", "--no-lock"], None),
        1,
        INIT,
    );
}

#[test]
fn run_verify_and_pre_push_stay_within_their_git_budgets() {
    let scratch = Scratch::new("outside");
    let contract = scratch.config.join("sykli.json");
    fs::write(&contract, CONTRACT).unwrap();
    let contract = contract.to_str().unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", contract])
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    let facts = scratch.facts();
    let url = scratch.origin_url();
    let none: [String; 0] = [];

    // The first accepted push finds no notes on the remote; the second finds
    // the first one's, and merges them.
    for (given, run, verify, push, accept) in [
        (
            &none[..],
            RUN,
            VERIFY_COMMIT,
            PRE_PUSH,
            and(PRE_PUSH, SHARE),
        ),
        (
            &facts[..],
            RUN_GIVEN,
            VERIFY_COMMIT_GIVEN,
            PRE_PUSH_GIVEN,
            and(PRE_PUSH_GIVEN, SHARE_AGAIN),
        ),
    ] {
        let label = if given.is_empty() { "" } else { " (given)" };
        let head = scratch.git(&["rev-parse", "HEAD"]);
        within(
            &format!("run{label}"),
            scratch.counted(&with(&["run", contract], given), None),
            0,
            run,
        );
        let receipt = scratch.base.join(format!("receipt{}.json", given.len()));
        let (out, _) = scratch.counted(&with(&["run", contract, "--json"], given), None);
        fs::write(&receipt, out.stdout).unwrap();
        within(
            &format!("verify --commit{label}"),
            scratch.counted(
                &with(
                    &[
                        "verify",
                        receipt.to_str().unwrap(),
                        "--contract",
                        contract,
                        "--commit",
                        "HEAD",
                    ],
                    given,
                ),
                None,
            ),
            0,
            verify,
        );
        let pre_push = with(
            &[
                "hook",
                "pre-push",
                "--contract",
                contract,
                "--branch",
                "main",
            ],
            given,
        );
        let mut accepted = pre_push.clone();
        accepted.extend(["origin", url.as_str()]);
        let line = |sha: &str| format!("refs/heads/work {sha} refs/heads/main {ZEROS}\n");
        within(
            &format!("pre-push, accepted{label}"),
            scratch.counted(&accepted, Some(&line(&head))),
            0,
            &accept,
        );
        // A new commit with no receipt is refused, within the same budget.
        fs::write(
            scratch.repo.join("file.txt"),
            format!("one\n{}\n", given.len()),
        )
        .unwrap();
        let unverified = scratch.commit("no receipt");
        within(
            &format!("pre-push, refused{label}"),
            scratch.counted(&accepted, Some(&line(&unverified))),
            3,
            push,
        );
        fs::write(scratch.repo.join("file.txt"), "one\n").unwrap();
        scratch.commit("back to one");
    }
}

/// A task that uses `${worktree_cache}` costs no git process: which worktree
/// a run is in is read from its `.git` (a directory in the main checkout, a
/// `gitdir:` file in a linked worktree), never asked of git. Each run
/// counted here is a first run in its worktree, and its task fails unless it
/// got the directory, so each count measured a run that expanded it.
/// Unix only: the clones registry and the budget it serves are `cfg(unix)`
/// (Windows makes the directories but never prunes), as every test in
/// `tests/worktree_cache.rs` is.
#[cfg(unix)]
#[test]
fn a_worktree_cache_costs_no_git_process() {
    let scratch = Scratch::new("worktree-cache");
    fs::write(
        scratch.repo.join("sykli.json"),
        CONTRACT.replace(
            r#""run":"test"#,
            r#""env":{"DIR":"${worktree_cache}/x"},"run":"mkdir \"$DIR\" && test"#,
        ),
    )
    .unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", "sykli.json"])
        .current_dir(&scratch.repo)
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    scratch.commit("contract");
    let linked = scratch.base.join("linked");
    let given = scratch.base.join("given");
    for worktree in [&linked, &given] {
        scratch.git(&[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            worktree.to_str().unwrap(),
        ]);
    }
    // Another clone on the machine, with a directory of its own: a run
    // bounds every registered clone's directories together, reading each
    // clone's store from the file system, never asking git about it.
    let other = scratch.base.join("other");
    scratch.git(&[
        "clone",
        "--quiet",
        scratch.repo.to_str().unwrap(),
        other.to_str().unwrap(),
    ]);
    let (out, _) = scratch.counted_in(&other, &["run", "sykli.json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    within(
        "run, main checkout",
        scratch.counted(&["run", "sykli.json"], None),
        0,
        RUN,
    );
    assert_eq!(
        fs::read_dir(scratch.base.join("state/sykli/clones"))
            .unwrap()
            .count(),
        2,
        "both clones are registered, so the counted run read both"
    );
    within(
        "run, linked worktree",
        scratch.counted_in(&linked, &["run", "sykli.json"], None),
        0,
        RUN,
    );
    let common = scratch.repo.join(".git");
    within(
        "run, linked worktree (given)",
        scratch.counted_in(
            &given,
            &[
                "--repo-root",
                given.to_str().unwrap(),
                "--git-common-dir",
                common.to_str().unwrap(),
                "run",
                "sykli.json",
            ],
            None,
        ),
        0,
        RUN_GIVEN,
    );
}

#[test]
fn a_committed_contract_and_a_guessed_branch_stay_within_the_budget() {
    let scratch = Scratch::new("inside");
    fs::write(scratch.repo.join("sykli.json"), CONTRACT).unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", "sykli.json"])
        .current_dir(&scratch.repo)
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    let head = scratch.commit("contract");
    scratch.git(&["update-ref", "refs/remotes/origin/main", &head]);
    scratch.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let facts = scratch.facts();
    let url = scratch.origin_url();
    let none: [String; 0] = [];
    for (given, verify, push) in [
        (&none[..], VERIFY_COMMIT, and(PRE_PUSH, SHARE)),
        (
            &facts[..],
            VERIFY_COMMIT_GIVEN,
            and(PRE_PUSH_GIVEN, SHARE_AGAIN),
        ),
    ] {
        let label = if given.is_empty() { "" } else { " (given)" };
        let receipt = scratch.base.join(format!("receipt{}.json", given.len()));
        let (out, _) = scratch.counted(&with(&["run", "sykli.json", "--json"], given), None);
        fs::write(&receipt, out.stdout).unwrap();
        within(
            &format!("verify --commit{label}"),
            scratch.counted(
                &with(
                    &[
                        "verify",
                        receipt.to_str().unwrap(),
                        "--contract",
                        "sykli.json",
                        "--commit",
                        "HEAD",
                    ],
                    given,
                ),
                None,
            ),
            0,
            verify,
        );
        let mut args = with(&["hook", "pre-push"], given);
        args.extend(["origin", url.as_str()]);
        within(
            &format!("pre-push, guessed branch{label}"),
            scratch.counted(
                &args,
                Some(&format!("refs/heads/work {head} refs/heads/main {ZEROS}\n")),
            ),
            0,
            &push,
        );
    }
}

/// The counter itself: a trace that is missing, empty, or that sykli could
/// not write is a failure, never a count of zero within every budget.
#[test]
fn a_count_without_a_trace_is_a_failure_not_zero() {
    let scratch = Scratch::new("vacuous");
    let missing = scratch.base.join("no-such-folder").join("trace.json");
    assert!(std::panic::catch_unwind(|| started(&missing)).is_err());
    let empty = scratch.base.join("empty.json");
    fs::write(&empty, "").unwrap();
    assert!(std::panic::catch_unwind(|| started(&empty)).is_err());
    // A real command whose trace cannot be written counts as no evidence.
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["hook", "pre-push", "--branch", "main", "origin", "/nowhere"])
        .current_dir(&scratch.repo)
        .env("GIT_TRACE2_EVENT", &missing)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(std::panic::catch_unwind(|| started(&missing)).is_err());
}

/// The inputs `verify --commit` recomputes come from the same single
/// `cat-file` process: a passing receipt edited to name another commit's
/// tree is refused for its inputs (exit 3) within the same budget, which
/// shows the commit's input entries were read there, not skipped.
#[test]
fn the_inputs_check_reads_the_commit_in_the_same_process() {
    let scratch = Scratch::new("inputs");
    let contract = scratch.config.join("sykli.json");
    fs::write(&contract, CONTRACT).unwrap();
    let contract = contract.to_str().unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", contract])
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    let (out, _) = scratch.counted(&["run", contract, "--json"], None);
    let mut receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    fs::write(scratch.repo.join("src/a.txt"), "changed\n").unwrap();
    let other = scratch.commit("another tree");
    let tree = scratch.git(&["rev-parse", "HEAD^{tree}"]);
    receipt["subject"]["tree_oid"] = tree.as_str().into();
    receipt["subject"]["head_tree_oid"] = tree.as_str().into();
    let path = scratch.base.join("rebound.json");
    fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
    let facts = scratch.facts();
    let none: [String; 0] = [];
    for (given, expected) in [
        (&none[..], VERIFY_COMMIT),
        (&facts[..], VERIFY_COMMIT_GIVEN),
    ] {
        let args = with(
            &[
                "verify",
                path.to_str().unwrap(),
                "--contract",
                contract,
                "--commit",
                &other,
            ],
            given,
        );
        let (out, started) = scratch.counted(&args, None);
        assert!(
            text(&out.stderr).contains("refused: inputs"),
            "{}",
            text(&out.stderr)
        );
        within("verify --commit, rebound", (out, started), 3, expected);
    }
}

/// A contract outside the repository, locked, for the tests below.
fn outside_contract(scratch: &Scratch) -> String {
    let contract = scratch.config.join("sykli.json");
    fs::write(&contract, CONTRACT).unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", contract.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    contract.to_str().unwrap().to_string()
}

/// `verify --commit` and the pre-push hook for `receipt` and HEAD, the
/// receipt being the only one in the worktree for the hook.
fn judged_at_head(
    scratch: &Scratch,
    contract: &str,
    receipt: &serde_json::Value,
    expected: &[&str],
    label: &str,
) {
    let head = scratch.git(&["rev-parse", "HEAD"]);
    let path = scratch.base.join(format!("{label}.json"));
    let url = scratch.origin_url();
    fs::write(&path, serde_json::to_vec(receipt).unwrap()).unwrap();
    within(
        &format!("verify --commit, {label}"),
        scratch.counted(
            &[
                "verify",
                path.to_str().unwrap(),
                "--contract",
                contract,
                "--commit",
                "HEAD",
            ],
            None,
        ),
        0,
        expected,
    );
    let _ = fs::remove_dir_all(scratch.repo.join(".sykli"));
    fs::create_dir_all(scratch.repo.join(".sykli")).unwrap();
    fs::write(
        scratch.repo.join(".sykli/receipt.json"),
        serde_json::to_vec(receipt).unwrap(),
    )
    .unwrap();
    within(
        &format!("pre-push, {label}"),
        scratch.counted(
            &[
                "hook",
                "pre-push",
                "--contract",
                contract,
                "--branch",
                "main",
                "origin",
                &url,
            ],
            Some(&format!("refs/heads/work {head} refs/heads/main {ZEROS}\n")),
        ),
        0,
        &and(expected, SHARE),
    );
}

/// A push that replaces a tip asks two things more, for the review (whether
/// the tip is an ancestor, and the review kept for the tree), before it
/// shares; and the hook's own push of the notes, which runs it again for
/// notes refs only, starts no git at all.
#[cfg(unix)]
#[test]
fn a_reviewed_push_and_the_hooks_own_notes_push_stay_within_their_budgets() {
    let scratch = Scratch::new("reviewed");
    let url = scratch.origin_url();
    fs::write(scratch.repo.join("sykli.json"), CONTRACT).unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", "sykli.json"])
        .current_dir(&scratch.repo)
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    let tip = scratch.commit("contract");
    scratch.git(&["push", "--quiet", "--no-verify", "origin", "main"]);
    fs::write(scratch.repo.join("file.txt"), "one\n\n").unwrap();
    fs::write(
        scratch.repo.join("sykli.json"),
        CONTRACT.replace("= one", "= one -o true"),
    )
    .unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", "sykli.json"])
        .current_dir(&scratch.repo)
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    let head = scratch.commit("change");
    let (out, _) = scratch.counted(&["run", "sykli.json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    // A review against the tip, as `sykli review` keeps it.
    let tree = scratch.git(&["rev-parse", "HEAD^{tree}"]);
    let review = serde_json::json!({
        "schema": "sykli-review.v1", "tree": tree, "head": head, "base": tip,
        "level": "fine", "findings": [], "reviewer": "codex", "authors": [],
        "independent": "unknown", "at": 1, "overruled": null,
        "reviewer_program": {"path": "/opt/agents/codex", "sha256": "0".repeat(64)},
    });
    let note = scratch.base.join("review.json");
    fs::write(&note, review.to_string()).unwrap();
    scratch.git(&[
        "notes",
        "--ref",
        "refs/notes/sykli/review",
        "add",
        "-F",
        note.to_str().unwrap(),
        &tree,
    ]);
    let line = format!("refs/heads/main {head} refs/heads/main {tip}\n");
    let (out, started) = scratch.counted(&["hook", "pre-push", "origin", &url], Some(&line));
    assert!(
        text(&out.stderr).contains("is reviewed fine"),
        "{}",
        text(&out.stderr)
    );
    within(
        "pre-push, reviewed",
        (out, started),
        0,
        &and(&and(PRE_PUSH, REVIEWED), SHARE),
    );

    let notes = format!(
        "refs/notes/sykli/receipt {head} refs/notes/sykli/receipt {ZEROS}\n\
         refs/notes/sykli/review {head} refs/notes/sykli/review {ZEROS}\n"
    );
    let trace = scratch.base.join("notes-trace.json");
    let out = stdio::output(
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["hook", "pre-push", "origin", &url])
            .current_dir(&scratch.repo)
            .env("GIT_TRACE2_EVENT", &trace)
            .env("GIT_CONFIG_GLOBAL", scratch.base.join("empty-gitconfig")),
        notes.as_bytes(),
    )
    .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "");
    assert!(!trace.exists(), "a push of notes alone started git");
}

/// A contract whose `land.person` covers what a push changes costs the push
/// two git processes more, and no more: the paths it changes (`diff-tree`)
/// and the approval kept for its tree (`notes show`). Without `land`, the
/// budgets above are unchanged.
#[cfg(unix)]
#[test]
fn a_push_that_waits_for_a_person_costs_a_diff_and_a_note_more() {
    let scratch = Scratch::new("approved");
    let url = scratch.origin_url();
    let contract = CONTRACT.replace("]}]}", r#"]}],"land":{"person":["file.txt"]}}"#);
    assert!(contract.contains("land"), "{contract}");
    fs::write(scratch.repo.join("sykli.json"), &contract).unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", "sykli.json"])
        .current_dir(&scratch.repo)
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    let tip = scratch.commit("contract");
    scratch.git(&["push", "--quiet", "--no-verify", "origin", "main"]);
    fs::write(scratch.repo.join("file.txt"), "one\n\n").unwrap();
    let head = scratch.commit("change");
    let (out, _) = scratch.counted(&["run", "sykli.json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let tree = scratch.git(&["rev-parse", "HEAD^{tree}"]);
    for (notes, note) in [
        (
            "refs/notes/sykli/review",
            serde_json::json!({
                "schema": "sykli-review.v1", "tree": tree, "head": head, "base": tip,
                "level": "fine", "findings": [], "reviewer": "codex", "authors": [],
                "independent": "unknown", "at": 1, "overruled": null,
                "reviewer_program": {"path": "/opt/agents/codex", "sha256": "0".repeat(64)},
            }),
        ),
        (
            "refs/notes/sykli/approval",
            serde_json::json!({
                "schema": "sykli-approval.v1", "tree": tree, "head": head, "base": tip,
                "why": "read it", "by": "Widget Test <widget@example.invalid>", "at": 1,
            }),
        ),
    ] {
        let file = scratch.base.join("note.json");
        fs::write(&file, note.to_string()).unwrap();
        scratch.git(&[
            "notes",
            "--ref",
            notes,
            "add",
            "-F",
            file.to_str().unwrap(),
            &tree,
        ]);
    }
    let line = format!("refs/heads/main {head} refs/heads/main {tip}\n");
    let (out, started) = scratch.counted(&["hook", "pre-push", "origin", &url], Some(&line));
    assert!(
        text(&out.stderr).contains("is approved against"),
        "{}",
        text(&out.stderr)
    );
    within(
        "pre-push, approved",
        (out, started),
        0,
        &and(
            &and(PRE_PUSH, &["merge-base", "diff-tree", "notes", "notes"]),
            SHARE,
        ),
    );
}

/// A receipt written before per-task input records has its inputs digest
/// recomputed from the commit's blobs, read in the second round of the same
/// `cat-file` that read the entries: it costs what a new receipt costs.
#[test]
fn an_older_receipt_is_judged_within_the_same_budget() {
    let scratch = Scratch::new("older");
    let contract = outside_contract(&scratch);
    let (out, _) = scratch.counted(&["run", &contract, "--json"], None);
    let mut receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    for task in receipt["tasks"].as_array_mut().unwrap() {
        task.as_object_mut().unwrap().remove("inputs");
    }
    judged_at_head(&scratch, &contract, &receipt, VERIFY_COMMIT, "older");
}

/// An input a checkout converts (here, line endings under `core.autocrlf`)
/// is compared with what a checkout of its blob gives: one `cat-file
/// --filters` for that input, and only for it.
#[test]
fn a_converted_input_costs_one_cat_file_of_its_own() {
    let scratch = Scratch::new("converted");
    let contract = outside_contract(&scratch);
    scratch.git(&["config", "core.autocrlf", "true"]);
    fs::write(scratch.repo.join("src/a.txt"), "a\r\n").unwrap();
    assert_eq!(scratch.git(&["diff", "--name-only"]), "", "the same blob");
    let (out, _) = scratch.counted(&["run", &contract, "--json"], None);
    let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(receipt["outcome"], "passed");
    judged_at_head(
        &scratch,
        &contract,
        &receipt,
        &["rev-parse", "cat-file", "cat-file"],
        "converted",
    );
}

/// `status --run` reads a run's journal from the common git directory: one
/// `git rev-parse` finds it, and with the repository given no git runs at
/// all. `status --commit` reads the commit as `verify --commit` does,
/// discovery and one `cat-file --batch`, however many receipts and runs of
/// its tree it judges. Each answer is checked too, so the counts measured
/// commands that did their work.
#[cfg(unix)]
#[test]
fn status_queries_stay_within_their_git_budgets() {
    let scratch = Scratch::new("status");
    let contract = scratch.config.join("sykli.json");
    fs::write(&contract, CONTRACT).unwrap();
    let contract = contract.to_str().unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", contract])
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    let mut runs = Vec::new();
    for _ in 0..2 {
        let (out, _) = scratch.counted(&["run", contract, "--json"], None);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        runs.push(receipt["run"].as_str().unwrap().to_owned());
    }
    let facts = scratch.facts();
    let none: [String; 0] = [];
    for given in [&none[..], &facts[..]] {
        let label = if given.is_empty() { "" } else { " (given)" };
        let status = with(&["status", "--run", &runs[0], "--json"], given);
        let out = if given.is_empty() {
            let (out, started) = scratch.counted(&status, None);
            within(
                &format!("status --run{label}"),
                (out.clone(), started),
                0,
                &["rev-parse"],
            );
            out
        } else {
            let (out, traced) = scratch.uncounted(&status);
            assert!(!traced, "status --run{label} started git");
            out
        };
        let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(answer["state"], "completed", "status --run{label}");

        let commit = with(
            &[
                "status",
                "--commit",
                "HEAD",
                "--contract",
                contract,
                "--json",
            ],
            given,
        );
        let (out, started) = scratch.counted(&commit, None);
        let expected: &[&str] = if given.is_empty() {
            &["rev-parse", "cat-file"]
        } else {
            &["cat-file"]
        };
        within(
            &format!("status --commit{label}"),
            (out.clone(), started),
            0,
            expected,
        );
        let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(answer["verdict"], "passed", "status --commit{label}");
        assert_eq!(answer["current"].as_array().unwrap().len(), 2);
        assert_eq!(answer["runs"].as_array().unwrap().len(), 2);
    }
}

/// `sykli status` with neither flag asks git a fixed number of times for
/// branch facts, however many branches there are: discovery, the branches and
/// the remote's (`for-each-ref`), how far each is from the base
/// (`for-each-ref` again), the reviews (`notes list`), and one `cat-file
/// --batch` for every commit, its contract and inputs, and every review. It
/// fetches nothing. Resolving an earlier review chain can add reads for its
/// heads and notes.
#[cfg(unix)]
#[test]
fn branch_status_asks_git_a_fixed_number_of_times() {
    branch_status_within("branches", CONTRACT, &[]);
}

/// With a landing workflow declared, `status` asks git twice more, however
/// many branches there are: the approvals (`notes list`) and the paths
/// every branch changes (one `diff-tree --stdin`).
#[cfg(unix)]
#[test]
fn branch_status_with_land_asks_git_twice_more() {
    let contract = CONTRACT.replace("]}]}", r#"]}],"land":{"person":["src/**"]}}"#);
    assert!(contract.contains("land"), "{contract}");
    branch_status_within("branches-land", &contract, &["notes", "diff-tree"]);
}

#[cfg(unix)]
fn branch_status_within(name: &str, contract: &str, land: &[&str]) {
    let scratch = Scratch::new(name);
    fs::write(scratch.repo.join("sykli.json"), contract).unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", "sykli.json"])
        .current_dir(&scratch.repo)
        .output()
        .unwrap();
    assert!(lock.status.success(), "{}", text(&lock.stderr));
    scratch.commit("contract");
    scratch.git(&["push", "--quiet", "--no-verify", "origin", "main"]);
    scratch.git(&["fetch", "--quiet", "origin"]);
    let run = || {
        let (out, _) = scratch.counted(&["run", "sykli.json"], None);
        assert!(out.status.success(), "{}", text(&out.stderr));
    };
    run();
    for branch in ["one", "two", "three"] {
        scratch.git(&["checkout", "--quiet", "-b", branch, "main"]);
        fs::write(scratch.repo.join("src/a.txt"), format!("{branch}\n")).unwrap();
        scratch.commit(branch);
        run();
    }
    let facts = scratch.facts();
    let none: [String; 0] = [];
    let plain = and(
        &[
            "rev-parse",
            "for-each-ref",
            "for-each-ref",
            "notes",
            "cat-file",
        ],
        land,
    );
    let given_plain = and(&["for-each-ref", "for-each-ref", "notes", "cat-file"], land);
    for (given, expected) in [(&none[..], &plain[..]), (&facts[..], &given_plain[..])] {
        let label = if given.is_empty() { "" } else { " (given)" };
        let (out, started) = scratch.counted(&with(&["status", "--json"], given), None);
        let answer: serde_json::Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", text(&out.stderr)));
        assert_eq!(answer["base"]["branch"], "main", "{answer}");
        let branches = answer["branches"].as_array().unwrap();
        assert_eq!(branches.len(), 4, "{answer}");
        for branch in branches {
            assert_eq!(branch["proof"], "proven", "{answer}");
        }
        within(&format!("status{label}"), (out, started), 0, expected);
    }
}
