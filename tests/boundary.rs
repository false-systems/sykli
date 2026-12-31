//! The Boundary: a receipt lets a commit through only when it is a clean,
//! passing run of exactly that commit's tree.

#[path = "support/stdio.rs"]
mod stdio;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// A git repository with `sykli.json` committed (and locked) as its only
/// content besides `file.txt`, and a bare remote `origin`, which an accepted
/// push to a gated branch shares its receipt with; it is kept inside the git
/// directory, so it goes with the fixture.
fn repo(name: &str, contract: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-boundary-{name}-{nonce}"));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("sykli.json"), contract).unwrap();
    fs::write(root.join("file.txt"), "one\n").unwrap();
    git(&root, &["init", "--quiet", "--initial-branch=main"]);
    git(&root, &["config", "user.name", "t"]);
    git(&root, &["config", "user.email", "t@t"]);
    let origin = root.join(".git/origin.git");
    git(
        &root,
        &["init", "--quiet", "--bare", origin.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    assert!(sykli(&root, &["lock", "sykli.json"]).status.success());
    commit(&root, "fixture");
    root
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "--all"]);
    git(root, &["commit", "--quiet", "--no-verify", "-m", message]);
    git(root, &["rev-parse", "HEAD"])
}

fn sykli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(args)
        .current_dir(root)
        .output()
        .unwrap()
}

/// Run the graph and keep the receipt outside the repository.
fn receipt(root: &Path) -> (PathBuf, serde_json::Value) {
    let out = sykli(root, &["run", "sykli.json", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let path = root.with_extension(format!("receipt-{}.json", value["started_at_ms"]));
    fs::write(&path, &out.stdout).unwrap();
    (path, value)
}

fn verify_commit(root: &Path, receipt: &Path, rev: &str) -> Output {
    sykli(
        root,
        &[
            "verify",
            receipt.to_str().unwrap(),
            "--contract",
            "sykli.json",
            "--commit",
            rev,
        ],
    )
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

const PASSING: &str =
    r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true","inputs":["file.txt"]}]}"#;

#[test]
fn verify_commit_accepts_a_clean_passing_run_of_that_commit() {
    let root = repo("accept", PASSING);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let (path, value) = receipt(&root);
    assert_eq!(value["subject"]["dirty"], false);
    for rev in [head.as_str(), "HEAD", "main"] {
        let out = verify_commit(&root, &path, rev);
        assert_eq!(out.status.code(), Some(0), "{rev}: {}", text(&out.stderr));
    }
    // A cached re-run is a pass too.
    let (cached, value) = receipt(&root);
    assert_eq!(value["outcome"], "cached");
    assert_eq!(verify_commit(&root, &cached, "HEAD").status.code(), Some(0));
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(cached);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verify_commit_refuses_a_receipt_of_another_commit() {
    let root = repo("other", PASSING);
    fs::write(root.join("file.txt"), "two\n").unwrap();
    commit(&root, "second");
    let (path, _) = receipt(&root);
    // The receipt matches the tree on disk, so plain verify passes ...
    assert_eq!(
        sykli(
            &root,
            &["verify", path.to_str().unwrap(), "--contract", "sykli.json"]
        )
        .status
        .code(),
        Some(0)
    );
    // ... but it is not a run of the parent commit.
    let out = verify_commit(&root, &path, "HEAD~1");
    assert_ne!(out.status.code(), Some(0));
    let reason = text(&out.stderr);
    assert_eq!(
        reason.trim().lines().count(),
        1,
        "one-line reason: {reason}"
    );
    assert!(reason.contains("commit"), "{reason}");
    let _ = fs::remove_file(path);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verify_commit_accepts_a_dirty_run_of_the_same_tree() {
    let root = repo("dirty", PASSING);
    // Run with an uncommitted edit, then commit exactly that edit: the
    // receipt's tree is the new commit's tree, so the run checked exactly
    // what the commit carries, though HEAD had not moved yet.
    fs::write(root.join("file.txt"), "two\n").unwrap();
    let (path, value) = receipt(&root);
    assert_eq!(value["subject"]["dirty"], true);
    commit(&root, "commit what ran");
    let out = verify_commit(&root, &path, "HEAD");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));

    // The tree still binds it: the same dirty receipt is no evidence for
    // the commit before, whose tree differs.
    let out = verify_commit(&root, &path, "HEAD~1");
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stdout));
    let _ = fs::remove_file(path);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verify_commit_refuses_a_failed_run() {
    let root = repo(
        "failed",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"false","inputs":["file.txt"]}]}"#,
    );
    let (path, value) = receipt(&root);
    assert_eq!(value["outcome"], "failed");
    assert_eq!(value["subject"]["dirty"], false);
    let out = verify_commit(&root, &path, "HEAD");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("outcome"),
        "{}",
        text(&out.stderr)
    );
    let _ = fs::remove_file(path);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verify_commit_cannot_verify_an_unknown_revision() {
    let root = repo("unknown", PASSING);
    let (path, _) = receipt(&root);
    let out = verify_commit(&root, &path, "no-such-branch");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("no-such-branch"),
        "{}",
        text(&out.stderr)
    );
    let _ = fs::remove_file(path);
    fs::remove_dir_all(root).unwrap();
}

/// The task reads `file.txt`, so it passes only while that file says `one`.
const READS_FILE: &str = r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"test \"$(cat file.txt)\" = one","inputs":["file.txt"]}]}"#;

#[test]
fn pre_commit_refuses_when_the_disk_is_not_what_is_staged() {
    let root = repo("staged", READS_FILE);
    // Stage a broken line, then put the disk back as HEAD has it: the commit
    // would carry the broken line, while the files on disk still pass.
    fs::write(root.join("file.txt"), "broken\n").unwrap();
    git(&root, &["add", "file.txt"]);
    fs::write(root.join("file.txt"), "one\n").unwrap();
    assert_eq!(
        sykli(&root, &["run", "sykli.json"]).status.code(),
        Some(0),
        "a run checks the disk, which passes"
    );
    let out = sykli(&root, &["hook", "pre-commit"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let message = text(&out.stderr);
    assert!(message.contains("file.txt"), "{message}");
    assert!(
        message.contains("differs from what this commit carries"),
        "{message}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_commit_refuses_untracked_files_the_commit_would_not_carry() {
    let root = repo("untracked", READS_FILE);
    fs::write(root.join("new.txt"), "scratch\n").unwrap();
    let out = sykli(&root, &["hook", "pre-commit"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("new.txt"),
        "{}",
        text(&out.stderr)
    );
    // Ignored files are not part of any tree, and `.sykli/` is sykli's own.
    fs::write(root.join(".gitignore"), "new.txt\n").unwrap();
    git(&root, &["add", ".gitignore"]);
    let out = sykli(&root, &["hook", "pre-commit"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_commit_runs_the_graph_on_exactly_what_is_staged() {
    let root = repo("gate", READS_FILE);
    // Staged and on disk alike: the commit's tree is what runs.
    fs::write(root.join("file.txt"), "broken\n").unwrap();
    git(&root, &["add", "file.txt"]);
    let out = sykli(&root, &["hook", "pre-commit"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("refusing"),
        "{}",
        text(&out.stderr)
    );

    fs::write(root.join("file.txt"), "one\n").unwrap();
    fs::write(root.join("other.txt"), "more\n").unwrap();
    git(&root, &["add", "--all"]);
    let out = sykli(&root, &["hook", "pre-commit"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

/// WP-11 review round 2 (blocking): a HEAD probe that fails other than
/// the quiet "no commit yet" — here a git that hangs on the probe, caught
/// by the bound — must not read as a first commit and wave the commit
/// through; it cannot be evaluated, and says so.
#[cfg(unix)]
#[test]
fn pre_commit_does_not_read_a_failed_head_probe_as_a_first_commit() {
    let root = repo("headprobe", PASSING);
    // A `git` that hangs only on the HEAD probe and is the real git
    // otherwise, so repository discovery still works and the probe is
    // what fails.
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(
        bin.join("git"),
        format!(
            "#!/bin/sh\ncase \" $* \" in\n  *\" rev-parse --verify --quiet HEAD \"*) exec sleep 60 ;;\n  *) exec {real} \"$@\" ;;\nesac\n"
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["hook", "pre-commit"])
        .current_dir(&root)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("cannot check the commit"),
        "{}",
        text(&out.stderr)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_commit_passes_where_there_is_no_contract() {
    let root = repo("nocontract", PASSING);
    git(&root, &["rm", "--quiet", "sykli.json", "sykli.lock"]);
    let out = sykli(&root, &["hook", "pre-commit"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("no sykli.json"),
        "{}",
        text(&out.stderr)
    );
    fs::remove_dir_all(root).unwrap();
}

const ZEROS: &str = "0000000000000000000000000000000000000000";

/// Feed git's pre-push lines (`<local ref> <local sha> <remote ref> <remote sha>`).
fn pre_push(root: &Path, remote: &str, lines: &[String]) -> Output {
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    stdio::output(
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["hook", "pre-push", remote])
            .arg(root.join(".git/origin.git"))
            .current_dir(root),
        input.as_bytes(),
    )
    .unwrap()
}

fn update(sha: &str, remote_ref: &str) -> String {
    format!("refs/heads/work {sha} {remote_ref} {ZEROS}")
}

#[test]
fn pre_push_malformed_object_ids_are_errors_not_panics() {
    let root = repo("push-malformed-oid", READS_FILE);
    for bad in ["aaaaaaaaaaa€", "abc", "HEAD"] {
        let out = pre_push(&root, "origin", &[update(bad, "refs/heads/main")]);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
        assert!(text(&out.stderr).contains("unexpected pre-push input line"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_push_to_main_requires_a_passing_receipt_of_the_pushed_commit() {
    let root = repo("push", READS_FILE);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("sykli run sykli.json"),
        "the refusal names the command that produces a receipt: {}",
        text(&out.stderr)
    );

    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));

    // `.sykli/receipt.json`, where the documented gate writes, counts too.
    let receipt = sykli(&root, &["run", "sykli.json", "--json"]);
    fs::remove_dir_all(root.join(".sykli/receipts")).unwrap();
    assert_eq!(
        pre_push(&root, "origin", &[update(&head, "refs/heads/main")])
            .status
            .code(),
        Some(3)
    );
    fs::write(root.join(".sykli/receipt.json"), receipt.stdout).unwrap();
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_push_refuses_a_failing_commit_on_main() {
    let root = repo("pushfail", READS_FILE);
    // A failing commit, with its honest receipt.
    fs::write(root.join("file.txt"), "broken\n").unwrap();
    let broken = commit(&root, "broken");
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(1));
    let out = pre_push(&root, "origin", &[update(&broken, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("outcome"),
        "{}",
        text(&out.stderr)
    );

    // A passing tree that only ever ran uncommitted: the run checked exactly
    // what the commit carries, so it counts.
    fs::write(root.join("file.txt"), "one\n").unwrap();
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    let fixed = commit(&root, "fixed");
    let out = pre_push(&root, "origin", &[update(&fixed, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_push_gates_only_the_default_branch() {
    let root = repo("pushbranch", READS_FILE);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let feature = update(&head, "refs/heads/feature");
    let out = pre_push(&root, "origin", std::slice::from_ref(&feature));
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // Deleting main would let it be pushed again as a new branch, with no
    // tip to review against: refused, with the way to do it on purpose.
    let delete = format!("(delete) {ZEROS} refs/heads/main {head}");
    let out = pre_push(&root, "origin", &[feature, delete]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("--no-verify"));
    // Without the remote's HEAD, main and master are the default branch.
    let master = pre_push(&root, "origin", &[update(&head, "refs/heads/master")]);
    assert_eq!(master.status.code(), Some(3));
    // With it, the remote's HEAD names the one default branch.
    git(&root, &["update-ref", "refs/remotes/origin/trunk", &head]);
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    );
    let trunk = pre_push(&root, "origin", &[update(&head, "refs/heads/trunk")]);
    assert_eq!(trunk.status.code(), Some(3), "{}", text(&trunk.stderr));
    let main = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(main.status.code(), Some(0), "{}", text(&main.stderr));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_push_passes_where_there_is_no_contract() {
    let root = repo("pushnocontract", PASSING);
    git(&root, &["rm", "--quiet", "sykli.json", "sykli.lock"]);
    let head = commit(&root, "no contract");
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let note = text(&out.stderr);
    assert_eq!(note.trim().lines().count(), 1, "{note}");
    assert!(note.contains("no sykli.json"), "{note}");
    fs::remove_dir_all(root).unwrap();
}

/// WP-06/D-04 desired behavior (ratified 2026-12-25), converted from the
/// WP-00 S1 characterization, which pinned the vulnerable behavior: a
/// contract with `tasks: []` and `land.review` off ran green (`run` exited 0
/// with `{"outcome":"passed","tasks":[]}`), `verify --commit` exited 0, and
/// the pre-push hook let the commit onto the gated branch (exit 0). D-04:
/// a zero-task FULL graph cannot issue proof. This regression proves run,
/// verify and pre-push agree, with the repository's documented
/// contract-validation error semantics — `run` exits 2, `validate` exits 1,
/// `verify` exits 2 naming the contract, the hook refuses (exit 3) — and
/// that a legacy empty receipt an older sykli wrote must not prove the
/// current tree. Valid empty *selections* keep their documented behavior
/// (exit 4, partial), pinned at the end and in
/// `selected_run_never_proves_the_commit` (tests/cli.rs).
#[test]
fn wp06_d04_an_empty_full_graph_cannot_run_verify_or_push_green() {
    // The fixture mirrors `repo`, but the empty contract is never locked:
    // `lock` refuses it too (exit 2), as the documentation lists it among
    // the commands that refuse an invalid contract.
    let root = std::env::temp_dir().join(format!(
        "sykli-boundary-wp06-d04-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[],"land":{"review":"off"}}"#,
    )
    .unwrap();
    fs::write(root.join("file.txt"), "one\n").unwrap();
    git(&root, &["init", "--quiet", "--initial-branch=main"]);
    git(&root, &["config", "user.name", "t"]);
    git(&root, &["config", "user.email", "t@t"]);
    let origin = root.join(".git/origin.git");
    git(
        &root,
        &["init", "--quiet", "--bare", origin.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    let head = commit(&root, "fixture");
    const REFUSAL: &str = "the contract declares no tasks";

    // `run` refuses the zero-task full graph: exit 2, saying why, and no
    // receipt is written.
    let out = sykli(&root, &["run", "sykli.json", "--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains(REFUSAL), "{}", text(&out.stderr));
    assert!(!root.join(".sykli/receipts").exists());
    let out = sykli(&root, &["validate", "sykli.json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains(REFUSAL), "{}", text(&out.stderr));
    let out = sykli(&root, &["lock", "sykli.json"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));

    // A legacy empty receipt, as an older sykli wrote it: schema-valid,
    // `passed`, no tasks, naming this tree. It must not verify — the contract
    // it names is refused before any digest is compared.
    let tree = git(&root, &["rev-parse", "HEAD^{tree}"]);
    let legacy = serde_json::json!({
        "schema": "sykli-receipt.v1",
        "contract_hash": "0000000000000000000000000000000000000000000000000000000000000000",
        "subject": {"tree_oid": tree, "inputs_digest": "0000000000000000000000000000000000000000000000000000000000000000", "dirty": false},
        "tasks": [],
        "outcome": "passed",
    });
    let path = root.with_extension("receipt-wp06-d04.json");
    fs::write(&path, legacy.to_string()).unwrap();
    let out = verify_commit(&root, &path, &head);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains(REFUSAL), "{}", text(&out.stderr));

    // The same legacy receipt where the hook looks must not let the push
    // onto the gated branch through.
    fs::create_dir_all(root.join(".sykli")).unwrap();
    fs::write(root.join(".sykli/receipt.json"), legacy.to_string()).unwrap();
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains(REFUSAL), "{}", text(&out.stderr));
    let _ = fs::remove_file(path);
    fs::remove_dir_all(&root).unwrap();

    // Valid empty selections are untouched: a non-empty contract whose
    // selection is empty stays partial (exit 4), and its receipt never
    // verifies as proof (exit 4, stage `selection`).
    let root = repo("wp06-d04-empty-selection", PASSING);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let out = sykli(
        &root,
        &["run", "sykli.json", "--changed", "unrelated", "--json"],
    );
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["outcome"], "partial", "{value}");
    assert_eq!(value["selected"], serde_json::json!([]), "{value}");
    assert_eq!(value["tasks"].as_array().map_or(0, Vec::len), 0, "{value}");
    let path = root.with_extension("receipt-wp06-d04-selection.json");
    fs::write(&path, &out.stdout).unwrap();
    let out = verify_commit(&root, &path, &head);
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let _ = fs::remove_file(path);
    fs::remove_dir_all(&root).unwrap();
}

fn hooks_dir(root: &Path) -> PathBuf {
    root.join(".git/hooks")
}

#[test]
fn install_writes_thin_hooks_every_worktree_shares() {
    let root = repo("install", PASSING);
    let worktree = root.with_extension("worktree");
    git(
        &root,
        &["worktree", "add", "--quiet", worktree.to_str().unwrap()],
    );
    // Installed from a linked worktree, the hooks land in the common dir.
    let out = sykli(&worktree, &["hook", "install"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    for name in ["pre-commit", "pre-push"] {
        let path = hooks_dir(&root).join(name);
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.starts_with("#!/bin/sh\n"), "{body}");
        assert!(
            body.contains(&format!("exec sykli hook {name} \"$@\"")),
            "{body}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "{name} is executable");
        }
    }
    // Idempotent.
    let before = fs::read(hooks_dir(&root).join("pre-push")).unwrap();
    let again = sykli(&root, &["hook", "install"]);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again.stderr));
    assert_eq!(fs::read(hooks_dir(&root).join("pre-push")).unwrap(), before);
    git(
        &root,
        &["worktree", "remove", "--force", worktree.to_str().unwrap()],
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn install_replaces_a_foreign_hook_only_with_force() {
    let root = repo("foreign", PASSING);
    fs::create_dir_all(hooks_dir(&root)).unwrap();
    let mine = "#!/bin/sh\necho mine\n";
    fs::write(hooks_dir(&root).join("pre-push"), mine).unwrap();
    let out = sykli(&root, &["hook", "install", "--pre-push"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("--force"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(hooks_dir(&root).join("pre-push")).unwrap(),
        mine
    );
    // Only the hook asked for is written.
    assert!(!hooks_dir(&root).join("pre-commit").exists());
    let out = sykli(&root, &["hook", "install", "--pre-push", "--force"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        fs::read_to_string(hooks_dir(&root).join("pre-push"))
            .unwrap()
            .contains("exec sykli hook pre-push")
    );
    assert!(!hooks_dir(&root).join("pre-commit").exists());
    // The replaced hook is kept beside it, and the output says where.
    let kept = hooks_dir(&root).join("pre-push.pre-sykli");
    assert_eq!(fs::read_to_string(&kept).unwrap(), mine);
    assert!(
        text(&out.stdout).contains("pre-push.pre-sykli"),
        "{}",
        text(&out.stdout)
    );
    // A sykli hook someone has edited is not rewritten without a word.
    let edited = format!(
        "{}echo also mine\n",
        fs::read_to_string(hooks_dir(&root).join("pre-push")).unwrap()
    );
    fs::write(hooks_dir(&root).join("pre-push"), &edited).unwrap();
    let out = sykli(&root, &["hook", "install", "--pre-push"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("edited"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(hooks_dir(&root).join("pre-push")).unwrap(),
        edited
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn install_refuses_when_core_hooks_path_points_elsewhere() {
    let root = repo("hookspath", PASSING);
    git(&root, &["config", "core.hooksPath", "elsewhere"]);
    let out = sykli(&root, &["hook", "install"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("core.hooksPath"),
        "{}",
        text(&out.stderr)
    );
    assert!(!hooks_dir(&root).join("pre-push").exists());
    // Pointing at the directory install writes is fine.
    let default = fs::canonicalize(root.join(".git")).unwrap().join("hooks");
    git(
        &root,
        &["config", "core.hooksPath", default.to_str().unwrap()],
    );
    let out = sykli(&root, &["hook", "install"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

/// Installed hooks, real `git commit` and `git push`, a bare origin, and the
/// binary under test as the `sykli` on PATH.
#[cfg(unix)]
#[test]
fn installed_hooks_gate_real_commits_and_pushes() {
    let root = repo("e2e", READS_FILE);
    let origin = root.with_extension("origin.git");
    let bin = Path::new(env!("CARGO_BIN_EXE_sykli")).parent().unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    // Hooks run: no --no-verify, and no global hooksPath can redirect them.
    let hooked = |args: &[&str]| {
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&root)
            .env("PATH", &path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    git(
        &root,
        &["init", "--quiet", "--bare", origin.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "set-url", "origin", origin.to_str().unwrap()],
    );
    assert!(sykli(&root, &["hook", "install"]).status.success());

    // A broken change staged while the disk still passes: refused.
    fs::write(root.join("file.txt"), "broken\n").unwrap();
    git(&root, &["add", "file.txt"]);
    fs::write(root.join("file.txt"), "one\n").unwrap();
    let out = hooked(&["commit", "--quiet", "-m", "sneak"]);
    assert!(!out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("differs from what this commit carries"),
        "{}",
        text(&out.stderr)
    );
    git(&root, &["reset", "--quiet"]);

    // A failing commit (made without hooks) cannot reach main.
    fs::write(root.join("file.txt"), "broken\n").unwrap();
    commit(&root, "broken");
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(1));
    let out = hooked(&["push", "--quiet", "origin", "main"]);
    assert!(!out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("refusing to push"),
        "{}",
        text(&out.stderr)
    );
    // A feature branch is not gated.
    let out = hooked(&["push", "--quiet", "origin", "main:feature"]);
    assert!(out.status.success(), "{}", text(&out.stderr));

    // Fixed through the pre-commit hook: its run is the commit's evidence,
    // so the push is accepted without a second run.
    fs::write(root.join("file.txt"), "one\n").unwrap();
    git(&root, &["add", "file.txt"]);
    let out = hooked(&["commit", "--quiet", "-m", "fixed"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let out = hooked(&["push", "--quiet", "origin", "main"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        git(&root, &["rev-parse", "HEAD"]),
        git(&origin, &["rev-parse", "main"])
    );
    fs::remove_dir_all(origin).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ci_checks_out_the_pull_request_head_not_the_merge_ref() {
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    let checkouts = ci.matches("uses: actions/checkout@").count();
    assert!(checkouts > 0);
    assert_eq!(
        ci.matches("ref: ${{ github.event.pull_request.head.sha || github.sha }}")
            .count(),
        checkouts,
        "every checkout names the pull request head"
    );
}

#[test]
fn ci_workflow_is_valid_yaml_with_the_review_job() {
    // A workflow that does not parse fails every run it belongs to; pin the
    // parse and the job's presence (review finding 2026-12-29: an unquoted
    // colon in a step name made the whole workflow invalid YAML).
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let jobs = document["jobs"]
        .as_mapping()
        .expect("ci.yml has a jobs mapping");
    assert!(
        jobs.get(serde_yaml::Value::String("review-pr".to_string()))
            .is_some(),
        "the review-pr job is declared"
    );
    for (name, job) in jobs.iter() {
        assert!(
            job["runs-on"].is_string() || job["runs-on"].is_sequence(),
            "job {name:?} names a runner"
        );
        if let Some(steps) = job["steps"].as_sequence() {
            for step in steps {
                assert!(
                    step["name"].is_string() || step["run"].is_string() || step["uses"].is_string(),
                    "every step is well formed"
                );
            }
        }
    }
}

#[test]
fn ci_builds_the_reviewing_binary_inside_the_base_worktree() {
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    // The base build must run with the base worktree as the working
    // directory: Cargo reads its hierarchical configuration from the
    // current directory upward, so building from the pull request checkout
    // would let the head's own .cargo/config.toml steer the "trusted"
    // build (review finding 2026-12-29).
    assert!(
        ci.contains("cd \"$base_dir\""),
        "the base build does not cd into the base worktree"
    );
    assert!(
        !ci.contains("--manifest-path"),
        "the base build still runs from the pull request checkout"
    );
    assert!(
        ci.contains("CARGO_TARGET_DIR=\"$base_dir/target\""),
        "the build pins its target dir inside the per-run worktree so a runner-user config redirect cannot move the binary (first real run bug, PR #175 run 52608800859)"
    );
    assert!(
        ci.contains("cp \"$bin\" \"$RUNNER_TEMP/sykli-review\""),
        "the copy uses an absolute path, independent of the working directory"
    );
    assert!(
        !ci.contains("cp target/debug/sykli"),
        "the relative copy that failed the first real run is gone"
    );
    assert!(
        ci.contains(
            "base_dir=\"$RUNNER_TEMP/base-sykli-${GITHUB_RUN_ID:-$$}-${GITHUB_RUN_ATTEMPT:-$$}\""
        ),
        "the worktree dir is unique per run and per re-run attempt (second real run bug, PR #178 run 52620109472)"
    );
    assert!(
        ci.contains("git worktree prune"),
        "the script prunes stale worktree registrations on the reused checkout before adding"
    );
    assert!(
        ci.contains("trap cleanup EXIT"),
        "the script always removes its worktree registration via an EXIT trap"
    );
    assert!(
        ci.contains("git worktree remove --force \"$base_dir\""),
        "the cleanup removes the per-run worktree with --force (build output is untracked)"
    );
}

#[cfg(unix)]
#[test]
fn ci_build_step_survives_reused_checkout_and_redirected_target_dir() {
    // Two real-run bugs, both from assuming a fresh hosted-style world on
    // a self-hosted runner that REUSES its checkout and $RUNNER_TEMP:
    // (1) PR #175 run 52608800859 — the base build succeeded but
    //     `cp target/debug/sykli` failed: the runner user's
    //     ~/.cargo/config.toml redirects [build] target-dir to a shared
    //     cache, so the binary never landed at <base-worktree>/target.
    // (2) PR #178 run 52620109472 — `git worktree add` at the FIXED path
    //     $RUNNER_TEMP/base-sykli failed with exit 128: "missing but
    //     already registered worktree" — the previous run's registration
    //     persisted in the reused checkout's .git/worktrees after temp
    //     cleanup deleted the directory.
    // Static pins cannot prove shell semantics (the round-4 look class),
    // so this test executes the step's actual run script against a stubbed
    // world modeling both: a stub cargo with cargo's real precedence
    // (CARGO_TARGET_DIR env beats the config redirect; without it the
    // binary goes to the shared cache) that LOGS ITS WORKING DIRECTORY,
    // and a stub git that keeps worktree-registration state (markers
    // under $STUB_GIT_STATE), logs its argv to $STUB_LOG, and answers
    // `worktree add` at an already-registered missing path with exit 128
    // and the exact production fatal message. The reused checkout is
    // pre-seeded with stale registrations (marker present, directory
    // missing) at the old fixed path and at the per-run path, modeling
    // run #178. Three scenarios run the script: success (review [look]:
    // the stub now proves the build's cwd is the base worktree, never
    // the PR checkout), build failure (review [look]: the EXIT trap still
    // cleans up and the exit code is preserved), and a build that
    // produces no binary (the fail-closed exit 2 path also cleans up).
    use std::os::unix::fs::PermissionsExt;

    struct World {
        root: PathBuf,
        checkout: PathBuf,
        runner_temp: PathBuf,
        state: PathBuf,
        log: PathBuf,
        per_run: PathBuf,
        shared: PathBuf,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    const RUN_ID: &str = "52620109472";
    const RUN_ATTEMPT: &str = "2";
    const BASE_SHA: &str = "0000000000000000000000000000000000000000";

    const GIT_STUB: &str = r#"#!/bin/sh
echo "git $* (cwd $(pwd))" >> "$STUB_LOG"
state="$STUB_GIT_STATE"
case "$1" in
  cat-file)
    exit 0
    ;;
  worktree)
    sub="$2"
    case "$sub" in
      prune)
        # Drop registrations whose worktree dir is missing (real prune).
        for marker in "$state"/*; do
          [ -f "$marker" ] || continue
          dir=$(cat "$marker")
          [ -d "$dir" ] || rm -f "$marker"
        done
        exit 0
        ;;
      add)
        # add --detach DIR REV
        dir="$4"
        marker="$state/$(basename "$dir")"
        if [ -f "$marker" ]; then
          registered=$(cat "$marker")
          if [ ! -d "$registered" ]; then
            echo "fatal: '$registered' is a missing but already registered worktree" >&2
            exit 128
          fi
          echo "fatal: '$dir' already exists" >&2
          exit 128
        fi
        if [ -e "$dir" ]; then
          echo "fatal: '$dir' already exists" >&2
          exit 128
        fi
        mkdir -p "$dir"
        echo "$dir" > "$marker"
        exit 0
        ;;
      remove)
        # remove --force DIR
        dir="$4"
        rm -rf "$dir"
        rm -f "$state/$(basename "$dir")"
        exit 0
        ;;
    esac
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
"#;

    const CARGO_STUB: &str = r#"#!/bin/sh
echo "cargo $* (cwd $(pwd))" >> "$STUB_LOG"
if [ "${FAKE_CARGO_EXIT:-0}" != "0" ]; then
  echo "error: could not compile sykli (stub failure)" >&2
  exit "$FAKE_CARGO_EXIT"
fi
if [ -n "$CARGO_TARGET_DIR" ]; then
  out="$CARGO_TARGET_DIR"
else
  out="$STUB_SHARED_TARGET"
fi
if [ "${FAKE_CARGO_NO_BIN:-0}" = "1" ]; then
  echo '    Finished dev profile [unoptimized] target(s) in 0.01s'
  exit 0
fi
mkdir -p "$out/debug"
printf 'stub-sykli-binary\n' > "$out/debug/sykli"
echo '    Finished dev profile [unoptimized] target(s) in 0.01s'
"#;

    const GH_STUB: &str = "#!/bin/sh\necho 0000000000000000000000000000000000000000\n";

    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let steps = document["jobs"]["review-pr"]["steps"]
        .as_sequence()
        .expect("review-pr has steps");
    let build = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains("Build the reviewing sykli"))
        })
        .expect("the build step exists");
    let script = build["run"]
        .as_str()
        .expect("the build step has a run script");
    assert!(
        !script.contains("${{"),
        "the build run script carries no unevaluated expressions, so executing it hermetically is faithful"
    );

    // Sets up a fresh world modeling the reused runner — checkout and temp
    // reused across runs, stale worktree registrations pre-seeded (marker
    // present, directory missing) at the old fixed path and at the per-run
    // path — then runs the build step's actual script in it.
    let run_scenario = |name: &str, extra_env: &[(&str, &str)]| -> (World, Output) {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("sykli-boundary-buildcopy-{name}-{nonce}"));
        let checkout = root.join("checkout");
        let runner_temp = root.join("runner-temp");
        let bin = root.join("bin");
        let shared = root.join("shared-target");
        let home = root.join("home");
        for dir in [&checkout, &runner_temp, &bin, &shared, &home] {
            fs::create_dir_all(dir).unwrap();
        }
        // A decoy config in the checkout: if the build ever ran there, the
        // head would steer it — the trust boundary the base-only build
        // exists for.
        fs::create_dir_all(checkout.join(".cargo")).unwrap();
        fs::write(
            checkout.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"/nonexistent/head-steered\"\n",
        )
        .unwrap();
        let state = checkout.join(".git").join("wtstate");
        fs::create_dir_all(&state).unwrap();
        let old_fixed = runner_temp.join("base-sykli");
        let per_run = runner_temp.join(format!("base-sykli-{RUN_ID}-{RUN_ATTEMPT}"));
        fs::write(state.join("base-sykli"), old_fixed.to_str().unwrap()).unwrap();
        fs::write(
            state.join(format!("base-sykli-{RUN_ID}-{RUN_ATTEMPT}")),
            per_run.to_str().unwrap(),
        )
        .unwrap();

        let write_stub = |name: &str, body: &str| {
            let path = bin.join(name);
            fs::write(&path, body).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write_stub("git", GIT_STUB);
        write_stub("cargo", CARGO_STUB);
        write_stub("gh", GH_STUB);

        let script_path = root.join("build-step.sh");
        fs::write(&script_path, script).unwrap();
        let log = root.join("stub.log");
        let mut cmd = Command::new("sh");
        cmd.arg(&script_path)
            .current_dir(&checkout)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.to_str().unwrap()))
            .env("HOME", &home)
            .env("RUNNER_TEMP", &runner_temp)
            .env("PR_BASE_SHA", BASE_SHA)
            .env("PR_NUMBER", "178")
            .env("GH_TOKEN", "stub")
            .env("GH_REPO", "false-systems/sykli")
            .env("STUB_SHARED_TARGET", &shared)
            .env("STUB_GIT_STATE", &state)
            .env("STUB_LOG", &log)
            .env("GITHUB_RUN_ID", RUN_ID)
            .env("GITHUB_RUN_ATTEMPT", RUN_ATTEMPT);
        for &(key, value) in extra_env {
            cmd.env(key, value);
        }
        let out = cmd.output().unwrap();
        (
            World {
                root,
                checkout,
                runner_temp,
                state,
                log,
                per_run,
                shared,
            },
            out,
        )
    };

    // Scenario 1: success on the reused checkout with stale registrations.
    let (w, out) = run_scenario("success", &[]);
    assert!(
        out.status.success(),
        "the build step must succeed on a reused checkout with stale worktree registrations and a redirected target dir: status {:?}, stderr {}",
        out.status.code(),
        text(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(w.runner_temp.join("sykli-review")).unwrap(),
        "stub-sykli-binary\n",
        "the reviewing binary is copied to $RUNNER_TEMP/sykli-review from wherever cargo actually put it"
    );
    let log = fs::read_to_string(&w.log).unwrap();
    assert!(
        log.contains("git worktree prune"),
        "the script prunes stale registrations on the reused checkout before adding: log was {log:?}"
    );
    assert!(
        log.contains(&format!(
            "git worktree add --detach {} {}",
            w.per_run.display(),
            BASE_SHA
        )),
        "the worktree add uses the per-run unique dir, not the fixed path: log was {log:?}"
    );
    assert!(
        log.contains(&format!(
            "git worktree remove --force {}",
            w.per_run.display()
        )),
        "the cleanup trap removes the per-run worktree registration: log was {log:?}"
    );
    assert!(
        log.contains(&format!("(cwd {})", w.per_run.display())),
        "the build runs with the base worktree as its working directory, never the PR checkout (review [look]: the stub now proves cwd): log was {log:?}"
    );
    assert!(
        !w.per_run.exists(),
        "the cleanup trap removed the per-run worktree directory"
    );
    assert!(
        !w.state
            .join(format!("base-sykli-{RUN_ID}-{RUN_ATTEMPT}"))
            .exists(),
        "the cleanup trap removed the per-run registration marker"
    );
    assert!(
        !w.state.join("base-sykli").exists(),
        "the prune dropped the stale registration at the old fixed path"
    );
    assert!(
        !w.checkout.join("target/debug/sykli").exists(),
        "the build never runs in the pull request checkout"
    );
    assert!(
        !w.shared.join("debug/sykli").exists(),
        "with the target dir pinned by the step, CI does not write into the runner user's shared cache"
    );

    // Scenario 2: the build fails — the EXIT trap must still clean up and
    // the failure's exit code must survive the trap (review [look]).
    let (w, out) = run_scenario("build-failure", &[("FAKE_CARGO_EXIT", "1")]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "a build failure keeps its exit code through the EXIT trap: stderr {}",
        text(&out.stderr)
    );
    assert!(
        text(&out.stderr).contains("could not compile"),
        "the stub build failure is what failed the step: stderr {}",
        text(&out.stderr)
    );
    let log = fs::read_to_string(&w.log).unwrap();
    assert!(
        log.contains(&format!(
            "git worktree remove --force {}",
            w.per_run.display()
        )),
        "the EXIT trap cleaned up the registration even on build failure: log was {log:?}"
    );
    assert!(
        !w.per_run.exists(),
        "the trap removed the per-run worktree even on build failure"
    );
    assert!(
        !w.state
            .join(format!("base-sykli-{RUN_ID}-{RUN_ATTEMPT}"))
            .exists(),
        "the trap removed the registration marker even on build failure"
    );
    assert!(
        !w.runner_temp.join("sykli-review").exists(),
        "no reviewing binary is copied when the build fails"
    );

    // Scenario 3: the build succeeds but produces no binary — the step
    // fails closed (exit 2, W-5) and the trap still cleans up.
    let (w, out) = run_scenario("no-binary", &[("FAKE_CARGO_NO_BIN", "1")]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "a build that produces no binary fails closed with exit 2 (W-5): stderr {}",
        text(&out.stderr)
    );
    assert!(
        text(&out.stderr).contains("produced no sykli binary"),
        "the fail-closed message names the missing binary: stderr {}",
        text(&out.stderr)
    );
    assert!(
        !w.per_run.exists(),
        "the trap still cleaned up on the fail-closed path"
    );
    assert!(
        !w.runner_temp.join("sykli-review").exists(),
        "no reviewing binary is copied on the fail-closed path"
    );
}

#[test]
fn ci_review_job_uses_the_runner_login_and_no_secret() {
    // Pivot 2026-12-29 (sykli#172 reopened, owner decision): the reviewer
    // is the existing codex installation on this Mac, authenticated through
    // the runner user's `codex login` — the original ratified W-4 design.
    // No repository secret, no provisioning: the retired CODEX_API_KEY
    // mapping is gone, nothing is npm-installed, and no toolchain action
    // runs (on a shared development Mac it must not mutate the user's
    // rustup default). The preflight fails closed on what is missing (W-5):
    // codex off the explicit PATH, `codex --version` failing, or the auth
    // file absent, empty, or not readable JSON.
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    assert!(
        !ci.contains("CODEX_API_KEY"),
        "the retired secret name is gone from the workflow"
    );
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let job = &document["jobs"]["review-pr"];
    // Any machine registered with the custom sykli-review label (this
    // Mac now, a Linux box later): only self-hosted plus the custom
    // label, no OS-specific labels, so GitHub load-balances across
    // online runners with matching labels.
    let runs_on = job["runs-on"]
        .as_sequence()
        .expect("review-pr runs on a label list");
    let labels = runs_on
        .iter()
        .filter_map(|label| label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        vec!["self-hosted", "sykli-review"],
        "runs-on names only the self-hosted and sykli-review labels (any OS)"
    );
    // The portable PATH: the FIRST step writes it to GITHUB_ENV, built
    // from the runner user's HOME — no absolute user paths anywhere in
    // the workflow, so the same file runs on macOS and Linux. The step
    // must stay first: every later step (run and action alike) reads
    // tools off this PATH, so a reordered job would run them without it.
    let steps = job["steps"].as_sequence().expect("review-pr has steps");
    let path_step = &steps[0];
    assert!(
        path_step["name"]
            .as_str()
            .is_some_and(|name| name.contains("portable PATH")),
        "the portable PATH step is the first step of the job (review finding: finding it anywhere would let a reorder pass)"
    );
    let path_run = path_step["run"]
        .as_str()
        .expect("the PATH step has a run script");
    assert!(
        path_run.contains(">> \"$GITHUB_ENV\""),
        "the PATH step writes PATH to GITHUB_ENV for every later step"
    );
    assert!(
        path_run.contains("$HOME/.cargo/bin") && path_run.contains("$HOME/.local/bin"),
        "PATH is built from the runner user's HOME (rustup cargo, user-local tools)"
    );
    assert!(
        path_run.contains("/usr/local/bin:/usr/bin:/bin:/opt/homebrew/bin"),
        "PATH ends with the system paths and /opt/homebrew/bin last as the Mac extra"
    );
    assert!(
        !ci.contains("/Users/"),
        "no absolute user paths anywhere in the workflow (portable across OS)"
    );
    assert!(
        !ci.contains("syklirunner"),
        "no isolated-user references remain (final owner decision 2026-12-29: runner as yair)"
    );
    assert!(
        ci.contains("Provisioning requirement per OS"),
        "the comments state the per-OS runner provisioning requirement"
    );
    // Linux runner registration, documented (owner decision 2026-12-29,
    // "portable + docs now": no Linux machine today, any Linux box joins
    // later with one command) — the registration command and the
    // portability statements are pinned.
    assert!(
        ci.contains("./config.sh --url https://github.com/false-systems/sykli"),
        "the comments document the one-command Linux runner registration"
    );
    assert!(
        ci.contains("--labels sykli-review"),
        "the registration command registers the sykli-review label"
    );
    assert!(
        ci.contains("registration-token"),
        "the registration command fetches a registration token via gh api"
    );
    assert!(
        ci.contains("OS-portable") && ci.contains("label-only runs-on, HOME-based PATH"),
        "the comments state the job is OS-portable (label-only runs-on, HOME-based PATH)"
    );
    assert!(
        ci.contains("the same workflow file serves macOS and Linux runners"),
        "the comments state the same workflow file serves macOS and Linux runners"
    );
    assert!(
        ci.contains("codex installed + logged in"),
        "the comments state each runner machine needs codex installed and logged in"
    );
    // Accepted residual: the factual mechanics are pinned; the owner's
    // acceptance itself is recorded on sykli#172 and in the PR body, not
    // enshrined as a pinned declaration in the workflow (review finding
    // 2026-12-29, class fix: no author-supplied acceptance may be pinned
    // as settled in ci.yml).
    assert!(
        ci.contains("already execute code on this Mac locally"),
        "the comments state same-repo authors already execute code locally"
    );
    assert!(
        ci.contains("only GitHub-triggered timing"),
        "the comments state the new element is only GitHub-triggered timing"
    );
    assert!(
        ci.contains("can drop the environment line"),
        "the comments state a same-repo PR can drop the environment line"
    );
    assert!(
        !ci.contains("ACCEPTED by the owner"),
        "no author-supplied acceptance declaration is enshrined in the workflow: decisions are recorded on the issue and in the PR body, not pinned as settled in ci.yml"
    );
    assert!(
        ci.contains("no new credential class"),
        "the comments state the codex token is no new credential class"
    );
    assert!(
        ci.contains("never executed by the review itself"),
        "the comments state PR code is read, never executed by the review"
    );
    for step in steps {
        if let Some(env) = step["env"].as_mapping() {
            for (key, value) in env {
                let key = key.as_str().unwrap_or("");
                let value = value.as_str().unwrap_or("");
                assert!(
                    !key.contains("CODEX_API_KEY") && !value.contains("secrets."),
                    "no step of the review job maps a repository secret"
                );
            }
        }
        let run = step["run"].as_str().unwrap_or("");
        assert!(
            !run.contains("npm install"),
            "the existing codex installation is used; nothing is installed"
        );
        assert!(
            !step["uses"]
                .as_str()
                .unwrap_or("")
                .contains("rust-toolchain"),
            "no toolchain action runs on this shared Mac"
        );
    }
    // The preflight checks the existing installation and the existing
    // login, and fails closed naming what is missing.
    let preflight = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains("Preflight"))
        })
        .expect("the preflight step exists");
    let run = preflight["run"]
        .as_str()
        .expect("the preflight has a run script");
    assert!(
        run.contains("command -v codex"),
        "the preflight checks codex on the explicit PATH"
    );
    assert!(
        run.contains("codex --version"),
        "the preflight verifies the existing installation runs"
    );
    assert!(
        run.contains("auth.json"),
        "the preflight checks the existing login's auth file"
    );
    assert!(
        run.contains("jq -e")
            && run.contains("(.tokens.access_token? // null) | type == \"string\" and length > 0"),
        "the preflight's jq filter requires a non-empty access_token, not just any JSON or metadata"
    );
    assert!(
        !run.contains("node -e"),
        "no inline program in any language performs the auth check"
    );
    assert!(
        run.contains("exit 2"),
        "the preflight fails closed, naming what is missing"
    );
    assert!(
        !run.contains("printenv") && !run.contains("cat \"$auth\""),
        "the preflight never reads a credential value into the log"
    );
    // Fork semantics, stated precisely (owner word 2026-12-29, final
    // decision: fork PRs are approval-gated by GitHub before any run
    // touches the self-hosted runner on this public repository); the
    // retired secret-withheld path is gone.
    assert!(
        ci.contains("waits for the owner's approval in the Actions UI"),
        "the job states the fork-PR approval gate in the Actions UI"
    );
    assert!(
        ci.contains("fork PRs are approval-gated"),
        "the job states fork PRs are approval-gated by GitHub"
    );
    assert!(
        ci.contains("before any run touches the self-hosted runner"),
        "the job states the fork gate applies before any run touches the runner"
    );
    assert!(
        !ci.contains("withholds repository secrets"),
        "the retired secret-withheld fork path is gone"
    );
}

#[test]
fn ci_review_job_carries_the_owner_approval_gate_with_its_scope_stated() {
    // Owner decision 2026-12-29 (option A, answering the pivot review's
    // blocking runner-security finding): the job names the sykli-review
    // Environment, whose required reviewers hold every run of the job as
    // defined on main until the owner approves it in the Actions UI
    // before any step executes on the Mac. The option-A review round
    // (blocking finding, 2026-12-29) established the gate's limit: a
    // pull_request event runs the workflow from the PR's merge ref, so a
    // pull request that modifies ci.yml runs its own definition and can
    // drop the environment line or add another self-hosted job — GitHub
    // has no repo-wide rule forcing self-hosted jobs through an
    // Environment. The comments must state both the gate and its limit
    // (W-7: no text may overclaim what the mechanism guarantees). The
    // owner's final decision 2026-12-29 (runner as yair, residual
    // accepted knowingly) is recorded on sykli#172 and in the PR body;
    // the residual's factual mechanics are pinned in
    // ci_review_job_uses_the_runner_login_and_no_secret.
    // Verified 2026-12-29 via read-only gh api: the Environment exists
    // with a required_reviewers rule (reviewer yairfalse,
    // prevent_self_review false).
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let job = &document["jobs"]["review-pr"];
    assert_eq!(
        job["environment"].as_str(),
        Some("sykli-review"),
        "the review-pr job names the sykli-review Environment (required reviewers = owner)"
    );
    assert!(
        ci.contains("every run of this job as defined on main"),
        "the comments scope the approval gate to the job as defined on main"
    );
    assert!(
        ci.contains("waits for the owner's approval in the Actions UI"),
        "the comments state the owner approval wait in the Actions UI"
    );
    assert!(
        ci.contains("The gate binds the job as main defines it"),
        "the comments state what the gate binds"
    );
    assert!(
        ci.contains("repo-wide rule forcing self-hosted jobs"),
        "the comments state that GitHub cannot enforce the gate repo-wide"
    );
}

#[test]
fn ci_review_job_runs_on_a_manual_dispatch_with_a_pr_number() {
    // WP-13 slice 1 acceptance (sykli#172): a workflow_dispatch re-run
    // produces a fresh note. A dispatch carries no pull request number, so
    // the workflow takes one as an input and the job validates it before
    // spending hosted minutes — a dispatch without a valid number fails
    // visibly (W-5), never silently skips. The input is required by the
    // owner's word 2026-12-29 (the fail-closed default over a visible
    // failure on absence); the resolve step still validates the number.
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    assert!(
        ci.contains("pr_number:"),
        "workflow_dispatch declares the pr_number input"
    );
    assert!(
        ci.contains("required: true"),
        "the pr_number dispatch input is required (owner word 2026-12-29)"
    );
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let job = &document["jobs"]["review-pr"];
    let condition = job["if"]
        .as_str()
        .expect("the review-pr job has an if condition");
    assert!(
        condition.contains("github.event_name == 'pull_request'"),
        "the review-pr job runs on pull_request events"
    );
    assert!(
        condition.contains("github.event_name == 'workflow_dispatch'"),
        "the review-pr job runs on workflow_dispatch"
    );
    // The number reaches later steps through the environment, never
    // interpolated into a script: a dispatch input is free text.
    let steps = job["steps"].as_sequence().expect("review-pr has steps");
    let resolve = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains("Resolve the pull request number"))
        })
        .expect("the resolve step exists");
    assert_eq!(
        resolve["id"].as_str(),
        Some("pr"),
        "the resolve step publishes the number as an output"
    );
    let run = resolve["run"]
        .as_str()
        .expect("the resolve step has a run script");
    assert!(
        run.contains("exit 2"),
        "a dispatch without a valid number fails closed"
    );
    let review = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains("sykli review"))
        })
        .expect("the review step exists");
    let review_run = review["run"]
        .as_str()
        .expect("the review step has a run script");
    assert!(
        review_run.contains("\"$PR_NUMBER\""),
        "the review step reads the number from the environment"
    );
    assert!(
        !review_run.contains("${{"),
        "no event value is interpolated into the review script"
    );
}

#[test]
fn ci_review_job_never_builds_the_pull_request_checkout() {
    // Blocking finding of this slice's review round 1, kept as a gate check
    // (the W-7 pattern): the reviewing binary must come from the base
    // worktree and from nothing else — a fallback that builds the pull
    // request checkout would run PR-controlled build scripts with the write
    // token and hand the resulting binary the reviewer credential. When the
    // base cannot provide the command, the job fails closed instead of
    // building the head; the bootstrap exception is history, not a path.
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let job = &document["jobs"]["review-pr"];
    let steps = job["steps"].as_sequence().expect("review-pr has steps");
    let builds = steps
        .iter()
        .filter_map(|step| step["run"].as_str())
        .map(|run| run.matches("cargo build").count())
        .sum::<usize>();
    assert_eq!(
        builds, 1,
        "no step of the review job builds anything but the one base build"
    );
    let build = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains("Build the reviewing sykli"))
        })
        .expect("the build step exists");
    let run = build["run"]
        .as_str()
        .expect("the build step has a run script");
    let cd = run
        .find("cd \"$base_dir\"")
        .expect("the build cds into the base worktree");
    let compile = run.find("cargo build").expect("the build compiles");
    assert!(
        compile > cd,
        "the only cargo build runs inside the base worktree, never the pull request checkout"
    );
    assert!(
        run.contains("exit 2"),
        "a base that cannot provide the command fails closed, never falls back to building the head"
    );
}

#[test]
fn ci_review_job_reviews_the_head_its_check_names() {
    // Review findings of this slice's rounds 1 and 2, pinned so they stay
    // fixed: a re-run of an older run must not attach its check to a commit
    // the review did not see — the resolve step compares the event's head
    // with the pull request's current head and fails closed on a mismatch,
    // and the review step re-checks the head after the command, because the
    // pull request can move while the run works — and the fresh hosted
    // checkout must fetch the shared review notes, so a CI review sees
    // earlier rounds instead of always starting first; a failed lookup of
    // that ref fails closed rather than silently publishing a first round.
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let job = &document["jobs"]["review-pr"];
    let steps = job["steps"].as_sequence().expect("review-pr has steps");
    let resolve = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains("Resolve the pull request number"))
        })
        .expect("the resolve step exists");
    let run = resolve["run"]
        .as_str()
        .expect("the resolve step has a run script");
    assert!(
        run.contains("headRefOid"),
        "the resolve step reads the pull request's current head"
    );
    assert!(
        run.contains("EVENT_HEAD_SHA"),
        "the resolve step compares it with the head the event names"
    );
    assert!(run.contains("exit 2"), "a stale re-run fails closed");
    let review = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains("sykli review"))
        })
        .expect("the review step exists");
    let review_run = review["run"]
        .as_str()
        .expect("the review step has a run script");
    assert!(
        review_run.contains("headRefOid") && review_run.contains("EVENT_HEAD_SHA"),
        "the review step re-checks the head after the command: a pull request that moved while the run worked fails closed"
    );
    // Position, not just presence (review finding, round 3): the re-check
    // must come after the command runs, and the command's exit code must be
    // what the step exits with.
    let command = review_run
        .find("review --pr")
        .expect("the review step invokes the command");
    let recheck = review_run
        .find("headRefOid")
        .expect("the review step re-reads the head");
    assert!(
        recheck > command,
        "the head is re-checked after the command runs, not before it"
    );
    assert!(
        review_run.contains("exit \"$code\""),
        "the command's exit code is propagated unchanged"
    );
    let fetch = steps
        .iter()
        .find(|step| {
            step["run"].as_str().is_some_and(|run| {
                run.contains("git fetch") && run.contains("refs/notes/sykli/review")
            })
        })
        .expect("a step fetches the shared review notes so earlier rounds are visible");
    let fetch_run = fetch["run"]
        .as_str()
        .expect("the fetch step has a run script");
    assert!(
        fetch_run.contains("--exit-code"),
        "the fetch step distinguishes an absent notes ref from a failed lookup"
    );
    // Position, not just presence (review finding, round 3): the fail-closed
    // exit must sit in the failed-lookup branch, not somewhere the absent-ref
    // branch could reach.
    let error_branch = fetch_run
        .find("*)")
        .expect("the fetch step has a failed-lookup branch");
    let fail_closed = fetch_run
        .find("exit 2")
        .expect("the fetch step fails closed");
    assert!(
        fail_closed > error_branch,
        "the failed-lookup branch is the one that exits 2"
    );
}

/// The Action's verify step, run as the Action runs it, with this build.
#[cfg(unix)]
#[test]
fn the_action_verifies_the_receipt_against_the_pull_request_head() {
    let root = repo("action", PASSING);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let action_verify = |receipt: &Path, commit: &str| {
        let output = root.with_extension("github-output");
        let _ = fs::remove_file(&output);
        let out = Command::new("sh")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("action/verify.sh"))
            .current_dir(&root)
            .env("SYKLI_BINARY", env!("CARGO_BIN_EXE_sykli"))
            .env("SYKLI_CONTRACT", "sykli.json")
            .env("SYKLI_RECEIPT", receipt)
            .env("SYKLI_COMMIT", commit)
            .env("GITHUB_OUTPUT", &output)
            .env_remove("GITHUB_STEP_SUMMARY")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
        let code = fs::read_to_string(&output).unwrap();
        let _ = fs::remove_file(&output);
        (code, text(&out.stdout))
    };
    // Checked out at GitHub's merge commit, a clean, passing receipt of that
    // checkout is still not evidence for the pull request's head.
    fs::write(root.join("file.txt"), "merged\n").unwrap();
    commit(&root, "merge");
    let (merged, _) = receipt(&root);
    let (code, annotations) = action_verify(&merged, &head);
    assert_eq!(code.trim(), "code=3", "{annotations}");
    assert!(
        annotations.contains("is not a run of commit"),
        "{annotations}"
    );
    // Checked out at the head itself, it is.
    git(&root, &["checkout", "--quiet", &head]);
    let (at_head, _) = receipt(&root);
    let (code, annotations) = action_verify(&at_head, &head);
    assert_eq!(code.trim(), "code=0", "{annotations}");
    let _ = fs::remove_file(merged);
    let _ = fs::remove_file(at_head);
    fs::remove_dir_all(root).unwrap();
}

/// Review of the Boundary: `--commit` must judge the receipt against the
/// commit alone, whatever is checked out and whatever is uncommitted.
#[test]
fn verify_commit_judges_the_commit_not_the_checkout() {
    let root = repo("notcheckedout", PASSING);
    let first = git(&root, &["rev-parse", "HEAD"]);
    let (r1, _) = receipt(&root);
    // A second commit changes a file and the contract itself.
    fs::write(root.join("file.txt"), "two\n").unwrap();
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true","inputs":["file.txt"]},{"name":"u","run":"true"}]}"#,
    )
    .unwrap();
    assert!(sykli(&root, &["lock", "sykli.json"]).status.success());
    commit(&root, "second");
    // Uncommitted noise on top: an unstaged edit and an untracked file.
    fs::write(root.join("file.txt"), "three\n").unwrap();
    fs::write(root.join("editor.swp"), "x").unwrap();

    let out = verify_commit(&root, &r1, &first);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    // Plain verify still judges the live checkout.
    let live = sykli(
        &root,
        &["verify", r1.to_str().unwrap(), "--contract", "sykli.json"],
    );
    assert_ne!(live.status.code(), Some(0));
    // A receipt of another tree is still refused, checked out or not.
    let out = verify_commit(&root, &r1, "HEAD");
    assert_eq!(
        out.status.code(),
        Some(3),
        "the commit's contract differs: {}",
        text(&out.stderr)
    );
    git(&root, &["checkout", "--quiet", "--", "file.txt"]);
    fs::remove_file(root.join("editor.swp")).unwrap();
    let (r2, _) = receipt(&root);
    let out = verify_commit(&root, &r2, &first);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    fs::write(root.join("editor.swp"), "x").unwrap();
    let out = verify_commit(&root, &r2, "HEAD");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let _ = fs::remove_file(r1);
    let _ = fs::remove_file(r2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verify_commit_reads_the_contract_from_the_commit_even_when_it_is_gone_from_disk() {
    let root = repo("contractgone", PASSING);
    let (r1, _) = receipt(&root);
    fs::remove_file(root.join("sykli.json")).unwrap();
    fs::remove_file(root.join("sykli.lock")).unwrap();
    let out = verify_commit(&root, &r1, "HEAD");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    // A commit without that contract cannot be verified.
    git(&root, &["add", "--all"]);
    git(
        &root,
        &[
            "commit",
            "--quiet",
            "--no-verify",
            "-m",
            "drop the contract",
        ],
    );
    let out = verify_commit(&root, &r1, "HEAD");
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("sykli.json"),
        "{}",
        text(&out.stderr)
    );
    let _ = fs::remove_file(r1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_push_judges_the_pushed_commit_not_the_checkout() {
    let root = repo("pushnotcheckedout", READS_FILE);
    let first = git(&root, &["rev-parse", "HEAD"]);
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    fs::write(root.join("other.txt"), "more\n").unwrap();
    let second = commit(&root, "second");
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    // `git push origin <first>:main`, not checked out.
    let out = pre_push(&root, "origin", &[update(&first, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // A force-push of the older, verified commit over the newer one: its
    // receipt verifies, and on Linux and macOS the push is refused only
    // because it would drop a commit the branch has. Elsewhere the receipt
    // alone judges it.
    let force = format!("refs/heads/work {first} refs/heads/main {second}");
    let out = pre_push(&root, "origin", &[force]);
    let said = text(&out.stderr);
    assert!(said.contains("is a passing run of its tree"), "{said}");
    if cfg!(unix) {
        assert_eq!(out.status.code(), Some(3), "{said}");
        assert!(said.contains("has commits"), "{said}");
    } else {
        assert_eq!(out.status.code(), Some(0), "{said}");
    }
    // HEAD with an unrelated unstaged edit and an untracked file.
    fs::write(root.join("other.txt"), "edited\n").unwrap();
    fs::write(root.join("scratch.tmp"), "x").unwrap();
    let out = pre_push(&root, "origin", &[update(&second, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

/// `action/verify.sh`, as the Action runs it; returns (`code=` line, annotations).
#[cfg(unix)]
fn action_verify(root: &Path, receipt: &Path, commit: &str) -> (String, String) {
    let output = root.with_extension("github-output");
    let _ = fs::remove_file(&output);
    let out = Command::new("sh")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("action/verify.sh"))
        .current_dir(root)
        .env("SYKLI_BINARY", env!("CARGO_BIN_EXE_sykli"))
        .env("SYKLI_CONTRACT", "sykli.json")
        .env("SYKLI_RECEIPT", receipt)
        .env("SYKLI_COMMIT", commit)
        .env("GITHUB_OUTPUT", &output)
        .env_remove("GITHUB_STEP_SUMMARY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let code = fs::read_to_string(&output).unwrap().trim().to_string();
    let _ = fs::remove_file(&output);
    (code, text(&out.stdout))
}

/// `run` hashes the tree before tasks execute, so only the live check sees a
/// task that leaves a stray file behind; the Action keeps it beside --commit.
#[cfg(unix)]
#[test]
fn the_action_keeps_the_live_check_and_names_a_merge_checkout() {
    let root = repo(
        "actionlive",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"echo x > stray.txt","inputs":["file.txt"]}]}"#,
    );
    let (stray, _) = receipt(&root);
    assert_eq!(verify_commit(&root, &stray, "HEAD").status.code(), Some(0));
    let (code, annotations) = action_verify(&root, &stray, "HEAD");
    assert_eq!(code, "code=3", "{annotations}");
    fs::remove_file(root.join("stray.txt")).unwrap();
    fs::write(root.join(".gitignore"), "stray.txt\n").unwrap();
    commit(&root, "ignore the output");

    // GitHub's merge ref: a merge commit whose second parent is the head.
    let base = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["checkout", "--quiet", "-b", "topic"]);
    fs::write(root.join("file.txt"), "topic\n").unwrap();
    let head = commit(&root, "topic");
    git(&root, &["checkout", "--quiet", &base]);
    fs::write(root.join("other.txt"), "main moved\n").unwrap();
    commit(&root, "main moved");
    git(
        &root,
        &["merge", "--quiet", "--no-ff", "--no-edit", "topic"],
    );
    let (merged, _) = receipt(&root);
    let (code, annotations) = action_verify(&root, &merged, &head);
    assert_eq!(code, "code=3", "{annotations}");
    assert!(annotations.contains("merge commit"), "{annotations}");
    git(&root, &["checkout", "--quiet", &head]);
    let (at_head, _) = receipt(&root);
    let (code, annotations) = action_verify(&root, &at_head, &head);
    assert_eq!(code, "code=0", "{annotations}");
    for path in [stray, merged, at_head] {
        let _ = fs::remove_file(path);
    }
    fs::remove_dir_all(root).unwrap();
}

/// Review finding 2: whether a push is gated is decided from the commits,
/// not from the working tree.
#[test]
fn pre_push_refuses_a_commit_that_takes_the_gate_off_main() {
    let root = repo("pushdropgate", PASSING);
    let gated = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["rm", "--quiet", "sykli.json", "sykli.lock"]);
    let dropped = commit(&root, "drop the contract");
    // The remote's main, the line's fourth field, has the contract.
    let over = format!("refs/heads/main {dropped} refs/heads/main {gated}");
    let out = pre_push(&root, "origin", &[over]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("--no-verify"),
        "{}",
        text(&out.stderr)
    );
    // Unknown here, so the remote-tracking branch says what main has.
    git(&root, &["update-ref", "refs/remotes/origin/main", &gated]);
    let unknown = format!(
        "refs/heads/main {dropped} refs/heads/main 1111111111111111111111111111111111111111"
    );
    let out = pre_push(&root, "origin", std::slice::from_ref(&unknown));
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    // Putting the contract back on disk does not change the pushed commit.
    git(
        &root,
        &["checkout", &gated, "--", "sykli.json", "sykli.lock"],
    );
    let out = pre_push(&root, "origin", &[unknown]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));

    // And a pushed commit with a contract is gated with none on disk.
    git(&root, &["checkout", "--quiet", &gated]);
    fs::remove_file(root.join("sykli.json")).unwrap();
    let out = pre_push(&root, "origin", &[update(&gated, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_push_says_when_it_cannot_tell_the_default_branch() {
    let root = repo("pushtrunk", PASSING);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/trunk")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("git remote set-head origin --auto"),
        "{}",
        text(&out.stderr)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_push_with_one_refused_ref_is_refused_whole() {
    let root = repo("pushmulti", PASSING);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let out = pre_push(
        &root,
        "origin",
        &[
            update(&head, "refs/heads/feature"),
            update(&head, "refs/heads/main"),
        ],
    );
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

/// Review finding 3: `git diff` is silent for files marked assume-unchanged
/// or skip-worktree, so the hook compares the run's tree with the index.
#[test]
fn pre_commit_compares_the_run_with_the_tree_it_commits() {
    for bit in ["--assume-unchanged", "--skip-worktree"] {
        let root = repo("indexbits", READS_FILE);
        fs::write(root.join("file.txt"), "broken\n").unwrap();
        git(&root, &["add", "file.txt"]);
        fs::write(root.join("file.txt"), "one\n").unwrap();
        git(&root, &["update-index", bit, "file.txt"]);
        let out = sykli(&root, &["hook", "pre-commit"]);
        assert_eq!(out.status.code(), Some(3), "{bit}: {}", text(&out.stderr));
        assert!(
            text(&out.stderr).contains("not the tree being committed"),
            "{bit}: {}",
            text(&out.stderr)
        );
        fs::remove_dir_all(root).unwrap();
    }
}

/// Review finding 4: a receipt records a submodule as its gitlink, so content
/// a submodule has not committed is invisible to the tree. Such a run is
/// dirty, and `--commit` refuses it on its own account.
#[test]
fn a_modified_submodule_makes_the_run_dirty_and_is_refused_for_a_commit() {
    let root = repo(
        "submodule",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"test \"$(cat sub/file.txt)\" = one","inputs":["sub/file.txt"]}]}"#,
    );
    let sub = root.with_extension("sub");
    fs::create_dir(&sub).unwrap();
    git(&sub, &["init", "--quiet"]);
    fs::write(sub.join("file.txt"), "broken\n").unwrap();
    commit(&sub, "broken");
    git(
        &root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "--quiet",
            sub.to_str().unwrap(),
            "sub",
        ],
    );
    commit(&root, "add the submodule at a broken commit");
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(1));
    // Fix the file inside the submodule without committing it there.
    fs::write(root.join("sub/file.txt"), "one\n").unwrap();
    let (path, value) = receipt(&root);
    assert_eq!(value["outcome"], "passed");
    assert_eq!(value["subject"]["dirty"], true, "{}", value["subject"]);
    let out = verify_commit(&root, &path, "HEAD");
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stdout));
    assert!(
        text(&out.stderr).contains("submodule"),
        "{}",
        text(&out.stderr)
    );
    let _ = fs::remove_file(path);
    fs::remove_dir_all(sub).unwrap();
    fs::remove_dir_all(root).unwrap();
}

/// Where accepted pushes' receipts are kept: the common git directory.
fn kept_receipts(root: &Path) -> Vec<PathBuf> {
    match fs::read_dir(root.join(".git/sykli/receipts")) {
        Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
        Err(_) => Vec::new(),
    }
}

/// The house flow: commit in a worktree, push main through the hook, remove
/// the worktree. The receipt that verified the push must outlive it.
#[cfg(unix)]
#[test]
fn an_accepted_push_keeps_its_receipt_after_the_worktree_is_gone() {
    let root = repo("keepevidence", READS_FILE);
    let origin = root.with_extension("origin.git");
    let worktree = root.with_extension("worktree");
    let bin = Path::new(env!("CARGO_BIN_EXE_sykli")).parent().unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    git(
        &root,
        &["init", "--quiet", "--bare", origin.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "set-url", "origin", origin.to_str().unwrap()],
    );
    assert!(
        sykli(&root, &["hook", "install", "--pre-push"])
            .status
            .success()
    );
    git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "work",
            worktree.to_str().unwrap(),
        ],
    );
    fs::write(worktree.join("other.txt"), "work\n").unwrap();
    let pushed = commit(&worktree, "work");
    assert_eq!(
        sykli(&worktree, &["run", "sykli.json"]).status.code(),
        Some(0)
    );
    let out = Command::new("git")
        .args(["push", "--quiet", "origin", "work:main"])
        .current_dir(&worktree)
        .env("PATH", &path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    git(
        &root,
        &["worktree", "remove", "--force", worktree.to_str().unwrap()],
    );
    assert!(!worktree.exists());

    let kept = kept_receipts(&root);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let name = kept[0].file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with("rcpt_") && name.ends_with(".json") && name.len() == 5 + 64 + 5,
        "{name}"
    );
    let out = verify_commit(&root, &kept[0], &pushed);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    fs::remove_dir_all(origin).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_refused_push_keeps_nothing() {
    let root = repo("keepnothing", READS_FILE);
    let head = git(&root, &["rev-parse", "HEAD"]);
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    // main is accepted, master (also a default branch here) has no receipt
    // for its commit, so the whole push is refused and nothing is kept.
    fs::write(root.join("other.txt"), "more\n").unwrap();
    let unverified = commit(&root, "unverified");
    let out = pre_push(
        &root,
        "origin",
        &[
            update(&head, "refs/heads/main"),
            update(&unverified, "refs/heads/master"),
        ],
    );
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(kept_receipts(&root).is_empty());
    // Runs are journaled under .git/sykli/runs; nothing is kept as evidence.
    assert!(!root.join(".git/sykli/receipts").exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_symlinked_evidence_directory_is_refused_and_the_push_still_goes() {
    let root = repo("keeplink", READS_FILE);
    let head = git(&root, &["rev-parse", "HEAD"]);
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    let elsewhere = root.with_extension("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    // The run journaled itself under .git/sykli; the push needs only its
    // receipt, so the directory can be replaced by a link.
    fs::remove_dir_all(root.join(".git/sykli")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join(".git/sykli")).unwrap();
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("symbolic link"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    fs::remove_dir_all(elsewhere).unwrap();
    fs::remove_dir_all(root).unwrap();
}

/// `sykli hook pre-push` with extra environment, for the receipt budget.
fn pre_push_with(root: &Path, lines: &[String], env: &[(&str, &str)]) -> Output {
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    stdio::output(
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["hook", "pre-push", "origin"])
            .arg(root.join(".git/origin.git"))
            .envs(env.iter().copied())
            .current_dir(root),
        input.as_bytes(),
    )
    .unwrap()
}

/// Review of the kept evidence, finding 1: two first pushes at once must both
/// keep their receipt; creating the directory races, and losing is fine.
#[test]
fn concurrent_first_pushes_all_keep_their_receipt() {
    use std::io::Write;
    let root = repo("keeprace", READS_FILE);
    let head = git(&root, &["rev-parse", "HEAD"]);
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    for round in 0..5 {
        let _ = fs::remove_dir_all(root.join(".git/sykli"));
        let mut children = (0..12)
            .map(|_| {
                Command::new(env!("CARGO_BIN_EXE_sykli"))
                    .args(["hook", "pre-push", "origin"])
                    .arg(root.join(".git/origin.git"))
                    .current_dir(&root)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        // Each child waits on its input, so feeding them all releases them
        // together.
        let line = update(&head, "refs/heads/main");
        for child in &mut children {
            writeln!(child.stdin.take().unwrap(), "{line}").unwrap();
        }
        for child in children {
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
            assert!(
                !text(&out.stderr).contains("warning"),
                "round {round}: {}",
                text(&out.stderr)
            );
        }
        assert_eq!(kept_receipts(&root).len(), 1, "round {round}");
    }
    fs::remove_dir_all(root).unwrap();
}

/// Finding 2: keeping a receipt again makes it the newest, so eviction never
/// takes the only evidence for a commit just pushed again. Finding 5: stale
/// temporary files from an interrupted copy are pruned too.
#[test]
fn re_keeping_a_receipt_makes_it_the_newest() {
    let root = repo("keepagain", READS_FILE);
    let budget = [("SYKLI_RECEIPT_BUDGET", "2")];
    let a = git(&root, &["rev-parse", "HEAD"]);
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    let pushed = |sha: &str| pre_push_with(&root, &[update(sha, "refs/heads/main")], &budget);
    assert_eq!(pushed(&a).status.code(), Some(0));
    let kept_a = kept_receipts(&root);
    assert_eq!(kept_a.len(), 1);
    fs::write(root.join("other.txt"), "b\n").unwrap();
    let b = commit(&root, "b");
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    assert_eq!(pushed(&b).status.code(), Some(0));
    // A force-push back to A keeps A's receipt again.
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(pushed(&a).status.code(), Some(0));
    // A temporary file an interrupted copy left behind, long ago.
    let stale = root.join(".git/sykli/receipts/.rcpt_0.json.tmp-1");
    fs::write(&stale, "{").unwrap();
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))
        .unwrap();
    fs::write(root.join("other.txt"), "c\n").unwrap();
    let c = commit(&root, "c");
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    assert_eq!(pushed(&c).status.code(), Some(0));
    // Budget 2: B's receipt went, A's (kept again after B) stayed.
    let kept = kept_receipts(&root);
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept.contains(&kept_a[0]), "{kept:?}");
    assert!(!stale.exists(), "a stale temporary file is pruned");
    let out = verify_commit(&root, &kept_a[0], &a);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root).unwrap();
}

/// Inside a hook git prepends its exec path to PATH, and PATH is part of every
/// task's runtime. A run in a hook and the same run by hand must share keys.
#[cfg(unix)]
#[test]
fn a_hooked_run_and_a_manual_run_of_the_same_tree_share_the_cache() {
    let root = repo("hookpath", READS_FILE);
    let bin = Path::new(env!("CARGO_BIN_EXE_sykli")).parent().unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    assert!(
        sykli(&root, &["hook", "install", "--pre-commit"])
            .status
            .success()
    );
    fs::write(root.join("other.txt"), "more\n").unwrap();
    git(&root, &["add", "other.txt"]);
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["commit", "--quiet", "-m", "through the hook"])
        .current_dir(&root)
        .env("PATH", &path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    // The same tree by hand, with the PATH the test gave git.
    let manual = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "sykli.json", "--json"])
        .current_dir(&root)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert_eq!(manual.status.code(), Some(0), "{}", text(&manual.stderr));
    let receipt: serde_json::Value = serde_json::from_slice(&manual.stdout).unwrap();
    for task in receipt["tasks"].as_array().unwrap() {
        assert_eq!(task["outcome"], "cached", "{}", task["name"]);
    }
    fs::remove_dir_all(root).unwrap();
}

/// `sykli hook pre-push FLAGS... origin URL`, fed git's pre-push `lines`.
fn pre_push_flags(root: &Path, flags: &[&str], lines: &[String]) -> Output {
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    stdio::output(
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["hook", "pre-push"])
            .args(flags)
            .arg("origin")
            .arg(root.join(".git/origin.git"))
            .current_dir(root),
        input.as_bytes(),
    )
    .unwrap()
}

/// The caller knows which branch it protects; `refs/remotes/origin/HEAD` is
/// only a guess, and it can name another branch than the caller's.
#[test]
fn pre_push_branch_gates_exactly_the_named_branches() {
    let root = repo("pushnamed", READS_FILE);
    // A commit with no receipt.
    fs::write(root.join("file.txt"), "one\n\n").unwrap();
    let head = commit(&root, "no receipt");
    // origin/HEAD names develop, but main is the branch to protect.
    git(&root, &["update-ref", "refs/remotes/origin/develop", &head]);
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop",
        ],
    );
    let push = |flags: &[&str], remote_ref: &str| {
        pre_push_flags(&root, flags, &[update(&head, remote_ref)])
    };
    // The guess gates develop and lets main through.
    assert_eq!(push(&[], "refs/heads/main").status.code(), Some(0));
    // Named, main is gated whatever origin/HEAD says ...
    let out = push(&["--branch", "main"], "refs/heads/main");
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("refusing to push"));
    // ... and nothing else is, with no guess and no note about one.
    for other in ["refs/heads/develop", "refs/heads/feature"] {
        let out = push(&["--branch", "main"], other);
        assert_eq!(out.status.code(), Some(0), "{other}: {}", text(&out.stderr));
        assert!(
            !text(&out.stderr).contains("set-head"),
            "{}",
            text(&out.stderr)
        );
    }
    // Two names gate both.
    let both = ["--branch", "main", "--branch", "trunk2"];
    for gated in ["refs/heads/main", "refs/heads/trunk2"] {
        let out = push(&both, gated);
        assert_eq!(out.status.code(), Some(3), "{gated}: {}", text(&out.stderr));
    }
    assert_eq!(push(&both, "refs/heads/feature").status.code(), Some(0));
    // A tag passes, as it always has; a deletion of a named branch is
    // refused, and of another branch passes.
    let tag = format!("refs/tags/v1 {head} refs/tags/v1 {ZEROS}");
    let out = pre_push_flags(&root, &both, std::slice::from_ref(&tag));
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    for (deleted, code) in [("main", 3), ("feature", 0)] {
        let delete = format!("(delete) {ZEROS} refs/heads/{deleted} {head}");
        let out = pre_push_flags(&root, &both, &[delete]);
        assert_eq!(
            out.status.code(),
            Some(code),
            "{deleted}: {}",
            text(&out.stderr)
        );
    }
    let out = pre_push_flags(&root, &["--branch", "v1"], &[tag]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // With a receipt of the commit, the named branch takes it.
    assert_eq!(sykli(&root, &["run", "sykli.json"]).status.code(), Some(0));
    let out = push(&both, "refs/heads/main");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // A value that is not a branch name cannot gate anything: fail closed.
    // `HEAD` and a leading `-` pass `git check-ref-format` as refs, yet no
    // branch can have such a name; `git branch` refuses both too.
    for bad in [
        "refs/heads/main",
        "",
        "two words",
        "main..x",
        "HEAD",
        "-dash",
    ] {
        let out = push(&[&format!("--branch={bad}")], "refs/heads/main");
        assert_eq!(out.status.code(), Some(2), "{bad:?}: {}", text(&out.stderr));
        assert!(
            text(&out.stderr).contains("is not a branch name"),
            "{bad:?}: {}",
            text(&out.stderr)
        );
    }
    fs::remove_dir_all(root).unwrap();
}

/// After the host renames the default branch and a fetch prunes the old
/// one, origin/HEAD still names it. Gating a branch that is gone would gate
/// nothing, so the hook takes the default as unknown and says so.
#[test]
fn pre_push_takes_an_origin_head_naming_a_missing_ref_as_unknown() {
    let root = repo("pushstale", READS_FILE);
    fs::write(root.join("file.txt"), "one\n\n").unwrap();
    let head = commit(&root, "no receipt");
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/master",
        ],
    );
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let message = text(&out.stderr);
    for said in [
        "refs/remotes/origin/master, which does not exist",
        "git remote set-head origin --auto",
        "--branch",
    ] {
        assert!(message.contains(said), "{said}: {message}");
    }
    // Naming a ref that exists, it is the default branch again.
    git(&root, &["update-ref", "refs/remotes/origin/master", &head]);
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!text(&out.stderr).contains("does not exist"));
    fs::remove_dir_all(root).unwrap();
}

/// A commit whose contract differs from its own lock cannot pass any run;
/// the refusal says to re-lock, not to run.
#[test]
fn pre_push_names_sykli_lock_when_the_commit_contract_drifted() {
    let root = repo("pushdrift", READS_FILE);
    fs::write(
        root.join("sykli.json"),
        READS_FILE.replace("= one", "= one && true"),
    )
    .unwrap();
    let head = commit(&root, "edited, not locked");
    let out = pre_push(&root, "origin", &[update(&head, "refs/heads/main")]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let message = text(&out.stderr);
    assert!(message.contains("sykli lock sykli.json"), "{message}");
    fs::remove_dir_all(root).unwrap();
}

/// `refs/remotes/REMOTE/HEAD` is read as git reads it. Without --branch, each
/// of these named the default branch to git, and the hook must gate it:
/// `ref:` with no space or with a tab before the target, and remotes named
/// `HEAD` and `@`, which git allows.
#[test]
fn pre_push_reads_the_remote_head_as_git_does() {
    let root = repo("pushrefs", READS_FILE);
    fs::write(root.join("file.txt"), "one\n\n").unwrap();
    let head = commit(&root, "no receipt");
    let to_trunk = || [update(&head, "refs/heads/trunk")];
    git(&root, &["update-ref", "refs/remotes/origin/trunk", &head]);
    for spelling in [
        "ref:refs/remotes/origin/trunk\n",
        "ref:\trefs/remotes/origin/trunk\n",
    ] {
        fs::write(root.join(".git/refs/remotes/origin/HEAD"), spelling).unwrap();
        assert_eq!(
            git(&root, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
            "refs/remotes/origin/trunk",
            "git reads {spelling:?}"
        );
        let out = pre_push(&root, "origin", &to_trunk());
        assert_eq!(
            out.status.code(),
            Some(3),
            "{spelling:?}: {}",
            text(&out.stderr)
        );
    }
    for remote in ["HEAD", "@"] {
        git(
            &root,
            &["update-ref", &format!("refs/remotes/{remote}/trunk"), &head],
        );
        git(
            &root,
            &[
                "symbolic-ref",
                &format!("refs/remotes/{remote}/HEAD"),
                &format!("refs/remotes/{remote}/trunk"),
            ],
        );
        let out = pre_push(&root, remote, &to_trunk());
        assert_eq!(
            out.status.code(),
            Some(3),
            "remote {remote}: {}",
            text(&out.stderr)
        );
    }
    fs::remove_dir_all(root).unwrap();
}
