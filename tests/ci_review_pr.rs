//! Hermetic functional tests for the `review-pr` job's run scripts
//! (`.github/workflows/ci.yml`, WP-13 / sykli#172, landed in PR #174,
//! pivoted to the self-hosted runner with the runner user's existing codex
//! login in PR #175, and hardened in PR #178 after two real runner
//! failures: the build step now uses a per-run worktree dir, prunes stale
//! registrations, pins the target dir inside the worktree, copies the
//! binary by absolute path, fails closed when the build produced no binary,
//! and removes the worktree through an EXIT trap on every path).
//!
//! The boundary tests pin the workflow's static shape — substrings and their
//! positions — but a pin cannot prove what a shell script *does*. These tests
//! execute the job's actual `run` scripts, parsed out of the committed
//! ci.yml, under GitHub's own invocation on a runner
//! (`bash --noprofile --norc -eo pipefail`) against a stubbed world: fake
//! `git`, `gh`, `cargo` and `codex` on `PATH` log their argv to `$STUB_LOG`
//! and answer from `FAKE_*` environment variables, and the reviewing binary
//! is a fake that logs and exits with `$FAKE_REVIEW_EXIT`. The `PATH` is
//! exactly the world's own `bin` — the stubs plus the few real tools the
//! scripts invoke (plain utilities and, for the auth check, `jq`), each
//! symlinked in from wherever the host keeps it — so no real machine tool
//! (a system `codex`, `git` or `gh`) can leak in, and the auth check runs
//! the same `jq` filter the runner runs against test-written auth files.
//! Nothing here touches the network, a real repository or a real credential.
//!
//! Each scenario mutates the world around the script — an injected pull
//! request number, a head that moved, a failed lookup, a missing or broken
//! reviewer, an absent or unusable login, a manual dispatch, a failing
//! review — and asserts the exit code, the said message and which stubs were
//! never called. A mutation of the script itself (a dropped `|| code=$?`, a
//! moved `exit 2`, a weakened auth filter) changes the observed behavior and
//! fails these tests: that is the mutation class the static pins cannot
//! catch (PR #174, recorded flag 4; committed here per sykli#177).
//!
//! Fork pull requests are not a run-script scenario since the PR #175 pivot:
//! they are approval-gated by GitHub before any step runs (the
//! `environment: sykli-review` line), and the command's advisory-only mode
//! for them is covered by tests/pr.rs.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NONCE: AtomicU64 = AtomicU64::new(0);

/// The fake reviewing binary the build step "compiles" and the review step
/// executes: it logs its argv and exits with `$FAKE_REVIEW_EXIT`.
const FAKE_REVIEW_BINARY: &str = r#"#!/bin/sh
echo "sykli-review $*" >> "$STUB_LOG"
exit "${FAKE_REVIEW_EXIT:-0}"
"#;

/// The `git` stub: logs argv, then answers the subcommands the job's
/// scripts use from `FAKE_GIT_*` variables. `worktree add` really creates
/// the directory so the build step's `cd` succeeds, and exits with
/// `$FAKE_GIT_WORKTREE_EXIT` so a failed add can be simulated; `worktree
/// remove` really deletes the directory so the build step's EXIT-trap
/// cleanup is observable; `worktree prune` is a logged no-op; `cat-file -e`
/// exits with `$FAKE_GIT_CATFILE_EXIT` so a base that cannot provide the
/// command can be simulated.
const GIT_STUB: &str = r#"#!/bin/sh
echo "git $*" >> "$STUB_LOG"
case "$1" in
cat-file)
  exit "${FAKE_GIT_CATFILE_EXIT:-0}"
  ;;
worktree)
  shift
  case "${1:-}" in
  prune)
    exit 0
    ;;
  add)
    shift
    while [ $# -gt 0 ]; do
      case "$1" in
      --*)
        shift
        ;;
      *)
        mkdir -p "$1"
        break
        ;;
      esac
    done
    exit "${FAKE_GIT_WORKTREE_EXIT:-0}"
    ;;
  remove)
    shift
    while [ $# -gt 0 ]; do
      case "$1" in
      --*)
        shift
        ;;
      *)
        rm -rf "$1"
        break
        ;;
      esac
    done
    exit 0
    ;;
  *)
    exit 0
    ;;
  esac
  ;;
ls-remote)
  exit "${FAKE_GIT_LSREMOTE_EXIT:-0}"
  ;;
fetch)
  exit "${FAKE_GIT_FETCH_EXIT:-0}"
  ;;
*)
  exit 0
  ;;
esac
"#;

/// The `gh` stub: logs argv and answers `pr view --json <field>` from
/// `FAKE_GH_*` variables; a set `FAKE_GH_*_EXIT` makes that read fail the
/// way a network failure would.
const GH_STUB: &str = r#"#!/bin/sh
echo "gh $*" >> "$STUB_LOG"
field=""
previous=""
for argument in "$@"; do
  if [ "$previous" = "--json" ]; then
    field="$argument"
  fi
  previous="$argument"
done
case "$field" in
headRefOid)
  if [ -n "${FAKE_GH_HEAD_EXIT:-}" ]; then
    exit "$FAKE_GH_HEAD_EXIT"
  fi
  printf '%s\n' "${FAKE_GH_HEAD:-1111111111111111111111111111111111111111}"
  ;;
baseRefOid)
  if [ -n "${FAKE_GH_BASE_EXIT:-}" ]; then
    exit "$FAKE_GH_BASE_EXIT"
  fi
  printf '%s\n' "${FAKE_GH_BASE:-2222222222222222222222222222222222222222}"
  ;;
*)
  exit "${FAKE_GH_EXIT:-0}"
  ;;
esac
"#;

/// The `cargo` stub: logs argv, its working directory and the target dir
/// it was given, and "builds" the fake reviewing binary into
/// `$CARGO_TARGET_DIR/debug/sykli` — or `target/debug/sykli` of the current
/// directory when no target dir is pinned, as cargo itself resolves it — so
/// the build step's `cp` has something to copy. The cwd and target lines
/// pin the workflow's `cd "$base_dir"` and `CARGO_TARGET_DIR="$base_dir/target"`
/// functionally: without them the stub would build in whatever directory
/// it inherited and the copy would still succeed. `FAKE_CARGO_EXIT`
/// simulates a failed build; `FAKE_CARGO_NO_BIN=1` simulates a build that
/// succeeds but produces no binary (the step's fail-closed `[ ! -f "$bin" ]`
/// path, PR #178).
fn cargo_stub() -> String {
    format!(
        r#"#!/bin/sh
echo "cargo $*" >> "$STUB_LOG"
echo "cwd $(pwd)" >> "$STUB_LOG"
echo "target ${{CARGO_TARGET_DIR:-unset}}" >> "$STUB_LOG"
if [ "${{FAKE_CARGO_EXIT:-0}}" != "0" ]; then
  exit "$FAKE_CARGO_EXIT"
fi
if [ "${{FAKE_CARGO_NO_BIN:-0}}" = "1" ]; then
  exit 0
fi
out="${{CARGO_TARGET_DIR:-target}}"
mkdir -p "$out/debug"
cat > "$out/debug/sykli" <<'SYKLI_EOF'
{FAKE_REVIEW_BINARY}SYKLI_EOF
chmod +x "$out/debug/sykli"
exit 0
"#
    )
}

/// The `codex` stub: logs argv; `--version` exits with
/// `$FAKE_CODEX_VERSION_EXIT` so a broken installation can be simulated.
/// Presence on `PATH` is what `command -v codex` checks.
const CODEX_STUB: &str = r#"#!/bin/sh
echo "codex $*" >> "$STUB_LOG"
case "$1" in
--version)
  if [ -n "${FAKE_CODEX_VERSION_EXIT:-}" ]; then
    exit "$FAKE_CODEX_VERSION_EXIT"
  fi
  printf '%s\n' "codex-cli 0.180.0"
  ;;
*)
  exit 0
  ;;
esac
"#;

/// A stubbed world: a temporary directory holding the fake tools on `PATH`
/// (plus the few linked real tools), a `$RUNNER_TEMP`, `$GITHUB_OUTPUT` and
/// `$GITHUB_ENV` files, a `$HOME` for the auth-file scenarios, and the
/// `$STUB_LOG` every stub appends to. Each scenario builds its own, so no
/// state leaks between them.
struct World {
    root: PathBuf,
    bin: PathBuf,
    runner_temp: PathBuf,
    work: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
    log: PathBuf,
    github_output: PathBuf,
    github_env: PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        let nonce = NONCE.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "sykli-ci-review-pr-{name}-{}-{nanos}-{nonce}",
            std::process::id()
        ));
        let bin = root.join("bin");
        let runner_temp = root.join("runner-temp");
        let work = root.join("work");
        let home = root.join("home");
        let tmp = root.join("tmp");
        for directory in [&bin, &runner_temp, &work, &home, &tmp] {
            fs::create_dir_all(directory).unwrap();
        }
        let world = Self {
            log: root.join("stub.log"),
            github_output: root.join("github-output"),
            github_env: root.join("github-env"),
            root,
            bin,
            runner_temp,
            work,
            home,
            tmp,
        };
        world.stub("git", GIT_STUB);
        world.stub("gh", GH_STUB);
        world.stub("cargo", &cargo_stub());
        // The only real tools the scripts may reach: the plain utilities
        // the stubs and scripts invoke, linked into `bin` from wherever the
        // host keeps them. `touch` is linked so the injection scenarios'
        // sentinel files COULD be created if an injected command ever
        // executed — without it those assertions would be vacuous; `rm` so
        // the git stub's `worktree remove` really deletes the per-run
        // directory. `jq` is linked on demand by `with_jq`.
        for tool in [
            "mkdir", "cat", "chmod", "cp", "printf", "pwd", "touch", "rm",
        ] {
            world.link_tool(tool);
        }
        world
    }

    /// Resolve a real tool on the inherited `PATH` and symlink it into the
    /// world's `bin`, so the restricted `PATH` (exactly `bin`, nothing else)
    /// can run it while nothing else from the host leaks in. Panics loudly
    /// where the tool is absent altogether — every Unix host has these.
    fn link_tool(&self, tool: &str) {
        let path_var = std::env::var_os("PATH").unwrap_or_default();
        for directory in std::env::split_paths(&path_var) {
            let candidate = directory.join(tool);
            let Ok(meta) = fs::metadata(&candidate) else {
                continue;
            };
            if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
            let Ok(resolved) = fs::canonicalize(&candidate) else {
                continue;
            };
            let link = self.bin.join(tool);
            if link.exists() {
                return;
            }
            if std::os::unix::fs::symlink(&resolved, &link).is_ok() {
                return;
            }
        }
        panic!("required tool {tool:?} not found on PATH: this test needs it");
    }

    /// Link the real `jq` into the world's `bin` for the preflight's auth
    /// check. The check runs the same filter the runner runs, against
    /// test-written auth files; linking it into the restricted `PATH` (as
    /// opposed to merely finding it on the developer's own `PATH`) is what
    /// keeps the scenario honest on any provisioned host. `jq` is a host
    /// prerequisite of the Unix test suite, documented in CONTRIBUTING.md;
    /// `link_tool` fails loudly, naming the tool, when it is absent.
    fn with_jq(&self) {
        self.link_tool("jq");
    }

    /// Write an executable stub into the world's `bin`.
    fn stub(&self, name: &str, body: &str) {
        let path = self.bin.join(name);
        fs::write(&path, body).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
    }

    /// Put a `codex` on `PATH` (the preflight's presence check).
    fn with_codex(&self) {
        self.stub("codex", CODEX_STUB);
    }

    /// Install the fake reviewing binary where the build step would copy
    /// it, for the review-step scenarios that do not run the build.
    fn with_review_binary(&self) {
        let path = self.runner_temp.join("sykli-review");
        fs::write(&path, FAKE_REVIEW_BINARY).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
    }

    /// Write a codex auth file at `$HOME/.codex/auth.json` (the path the
    /// preflight reads when `CODEX_HOME` is unset).
    fn with_auth(&self, content: &str) {
        let directory = self.home.join(".codex");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("auth.json"), content).unwrap();
    }

    /// Run one step's `run` script the way GitHub runs it on a runner
    /// — `bash --noprofile --norc -eo pipefail` — with a cleared
    /// environment: the `PATH` is exactly the world's `bin` (stubs plus the
    /// few linked real tools, so no real machine tool — a system `codex`,
    /// `git` or `gh` — can leak in), plus the runner variables and the
    /// scenario's own `envs`.
    fn run(&self, script: &str, envs: &[(&str, &str)]) -> Output {
        let path = self.root.join("step.sh");
        fs::write(&path, script).unwrap();
        let mut command = Command::new("/bin/bash");
        command
            .args(["--noprofile", "--norc", "-eo", "pipefail"])
            .arg(&path)
            .current_dir(&self.work)
            .env_clear()
            .env("PATH", &self.bin)
            .env("HOME", &self.home)
            .env("TMPDIR", &self.tmp)
            .env("STUB_LOG", &self.log)
            .env("GITHUB_OUTPUT", &self.github_output)
            .env("GITHUB_ENV", &self.github_env)
            .env("RUNNER_TEMP", &self.runner_temp)
            .env("GH_TOKEN", "hermetic-test-token")
            .env("GH_REPO", "false-systems/sykli");
        for (key, value) in envs {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    /// Everything the stubs were asked to do, one line per call.
    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn github_output(&self) -> String {
        fs::read_to_string(&self.github_output).unwrap_or_default()
    }

    fn github_env(&self) -> String {
        fs::read_to_string(&self.github_env).unwrap_or_default()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The `run` script of the review-pr step whose name contains `named`,
/// parsed out of the committed workflow — the tests exercise the real
/// scripts, so an edit to ci.yml changes what runs here, and a renamed or
/// deleted step fails these tests loudly.
fn run_script(named: &str) -> String {
    let ci =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"))
            .unwrap();
    let document: serde_yaml::Value = serde_yaml::from_str(&ci).expect("ci.yml must parse as YAML");
    let steps = document["jobs"]["review-pr"]["steps"]
        .as_sequence()
        .expect("the review-pr job has steps");
    let step = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.contains(named))
        })
        .unwrap_or_else(|| panic!("no review-pr step named like {named:?}"));
    step["run"]
        .as_str()
        .unwrap_or_else(|| panic!("the review-pr step named like {named:?} has no run script"))
        .to_owned()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

/// The byte position of `needle` in the stub log, panicking with the log
/// when it is absent — used for position (not just presence) assertions.
fn position(log: &str, needle: &str) -> usize {
    log.find(needle)
        .unwrap_or_else(|| panic!("{needle:?} not in log:\n{log}"))
}

/// The worktree paths from every `git worktree add --detach` line in the
/// stub log. The base sha is the last whitespace-separated token; the path
/// before it may itself contain spaces (a TMPDIR with spaces), so the split
/// is at the LAST space — never a whitespace split of the whole line, which
/// would break on such hosts even though the workflow quotes the path.
fn add_paths(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| line.strip_prefix("git worktree add --detach "))
        .map(|rest| match rest.rsplit_once(' ') {
            Some((path, _base)) => path.to_string(),
            None => rest.to_string(),
        })
        .collect()
}

/// The per-run worktree directory the build step names for the given run
/// id and attempt (PR #178: the self-hosted runner reuses its checkout and
/// $RUNNER_TEMP across runs, so a fixed path collides with the previous
/// run's registration — the second real run failed exactly there).
fn per_run_worktree(world: &World, run_id: &str, attempt: &str) -> PathBuf {
    world
        .runner_temp
        .join(format!("base-sykli-{run_id}-{attempt}"))
}

#[test]
fn path_step_writes_the_portable_path_from_the_runner_home() {
    // The first step builds PATH from the runner user's HOME so the same
    // workflow file runs on macOS and Linux, and writes it to GITHUB_ENV
    // for every later step. The expansion must happen here, in the script,
    // not in the workflow text.
    let world = World::new("portable-path");
    let out = world.run(&run_script("Set the portable PATH"), &[]);
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    let expected = format!(
        "PATH={0}/.cargo/bin:{0}/.local/bin:/usr/local/bin:/usr/bin:/bin:/opt/homebrew/bin",
        world.home.display()
    );
    assert!(
        world.github_env().contains(&expected),
        "GITHUB_ENV holds {}",
        world.github_env()
    );
}

#[test]
fn resolve_rejects_a_number_that_is_not_digits() {
    // A dispatch input is free text; the resolve step refuses anything that
    // is not digits before the number is used anywhere. An injected value is
    // data, never code: nothing it names may come to exist, no tool may be
    // called, and no output may be published.
    let script = run_script("Resolve the pull request number");
    for (name, number) in [
        ("empty", ""),
        ("semicolon", "332; touch pwned-semicolon"),
        ("substitution", "$(touch pwned-substitution)"),
        ("space", "33 2"),
    ] {
        let world = World::new(name);
        let out = world.run(&script, &[("PR_NUMBER", number)]);
        assert_eq!(code(&out), 2, "{name}: {}", text(&out.stderr));
        assert!(
            text(&out.stderr).contains("no valid pull request number"),
            "{name}: {}",
            text(&out.stderr)
        );
        assert!(
            world.log().is_empty(),
            "{name}: no tool may be called: {}",
            world.log()
        );
        assert!(
            world.github_output().is_empty(),
            "{name}: no output may be written"
        );
        assert!(!world.work.join("pwned-semicolon").exists(), "{name}");
        assert!(!world.work.join("pwned-substitution").exists(), "{name}");
    }
}

#[test]
fn resolve_writes_the_number_and_checks_no_head_on_a_dispatch() {
    // A manual dispatch names no event head: the number is validated and
    // published, and no `gh` read happens at all.
    let world = World::new("dispatch");
    let out = world.run(
        &run_script("Resolve the pull request number"),
        &[("PR_NUMBER", "332")],
    );
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert_eq!(world.github_output().trim(), "number=332");
    assert!(
        world.log().is_empty(),
        "a dispatch reads no gh: {}",
        world.log()
    );
}

#[test]
fn resolve_compares_the_event_head_and_fails_closed_when_the_pr_moved() {
    let script = run_script("Resolve the pull request number");
    // The event head is still current: the check passes and the number is
    // published.
    let world = World::new("head-current");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("EVENT_HEAD_SHA", "aaaa"),
            ("FAKE_GH_HEAD", "aaaa"),
        ],
    );
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert!(
        world
            .log()
            .contains("gh pr view 332 --json headRefOid --jq .headRefOid"),
        "{}",
        world.log()
    );
    assert_eq!(world.github_output().trim(), "number=332");

    // The pull request moved since the run was triggered: fail closed and
    // publish nothing — the check must not attach to a commit the review
    // did not see.
    let world = World::new("head-moved");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("EVENT_HEAD_SHA", "aaaa"),
            ("FAKE_GH_HEAD", "bbbb"),
        ],
    );
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("moved since this run was triggered"),
        "{}",
        text(&out.stderr)
    );
    assert!(
        world.github_output().is_empty(),
        "a refused run publishes no number"
    );

    // The head read itself fails: the step fails visibly (W-5) and nothing
    // is published.
    let world = World::new("head-netfail");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("EVENT_HEAD_SHA", "aaaa"),
            ("FAKE_GH_HEAD_EXIT", "1"),
        ],
    );
    assert_ne!(code(&out), 0, "a failed head read must fail the step");
    assert!(world.github_output().is_empty());
}

#[test]
fn build_fails_closed_when_the_base_cannot_provide_the_command() {
    let script = run_script("Build the reviewing sykli");
    // The base does not carry src/pr.rs: no trusted binary can be built and
    // building the head is refused — no prune, no worktree, no cargo, no
    // binary. The EXIT trap is armed only after this check (PR #178), so no
    // cleanup runs on this path either.
    let world = World::new("base-lacks-command");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("PR_BASE_SHA", "bbbb"),
            ("FAKE_GIT_CATFILE_EXIT", "1"),
        ],
    );
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("does not carry src/pr.rs"),
        "{}",
        text(&out.stderr)
    );
    let log = world.log();
    assert!(log.contains("git cat-file -e bbbb:src/pr.rs"), "{log}");
    assert!(!log.contains("cargo"), "the head is never built: {log}");
    assert!(!log.contains("worktree"), "no worktree is touched: {log}");
    assert!(!world.runner_temp.join("sykli-review").exists());

    // The worktree cannot be added (PR #178: the reused checkout still
    // holds the previous run's registration): the prune ran first, the add
    // failed, and the EXIT trap still removes the per-run directory while
    // preserving the add's exit code.
    let world = World::new("worktree-fails");
    let base_dir = per_run_worktree(&world, "12345", "2");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("PR_BASE_SHA", "bbbb"),
            ("GITHUB_RUN_ID", "12345"),
            ("GITHUB_RUN_ATTEMPT", "2"),
            ("FAKE_GIT_WORKTREE_EXIT", "1"),
        ],
    );
    assert_eq!(
        code(&out),
        1,
        "the add's exit code is preserved through the trap: {}",
        text(&out.stderr)
    );
    let log = world.log();
    let prune = position(&log, "git worktree prune");
    let add = position(
        &log,
        &format!("git worktree add --detach {} bbbb", base_dir.display()),
    );
    assert!(prune < add, "the prune runs before the add: {log}");
    assert!(
        log.contains(&format!(
            "git worktree remove --force {}",
            base_dir.display()
        )),
        "the trap still cleans up after the failed add: {log}"
    );
    assert!(!log.contains("cargo"), "nothing is built: {log}");
    assert!(!base_dir.exists(), "the trap removed the per-run worktree");
    assert!(!world.runner_temp.join("sykli-review").exists());
}

#[test]
fn build_builds_inside_the_base_worktree_and_copies_the_binary() {
    let script = run_script("Build the reviewing sykli");
    // A pull_request event names the base sha. PR #178 hardened this step
    // after two real runner failures: the worktree dir is per-run (run id +
    // attempt, defaulting to the PID), stale registrations are pruned
    // before the add, the target dir is pinned inside the worktree, the
    // binary is copied by absolute path, and an EXIT trap removes the
    // worktree on every path.
    let world = World::new("base-build");
    let base_dir = per_run_worktree(&world, "12345", "2");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("PR_BASE_SHA", "bbbb"),
            ("GITHUB_RUN_ID", "12345"),
            ("GITHUB_RUN_ATTEMPT", "2"),
        ],
    );
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    let log = world.log();
    let prune = position(&log, "git worktree prune");
    let add = position(
        &log,
        &format!("git worktree add --detach {} bbbb", base_dir.display()),
    );
    assert!(prune < add, "the prune runs before the add: {log}");
    assert!(log.contains("cargo build --locked"), "{log}");
    assert!(
        log.contains(&format!("cwd {}", base_dir.display())),
        "the build runs inside the base worktree, not the checkout: {log}"
    );
    assert!(
        log.contains(&format!("target {}/target", base_dir.display())),
        "the target dir is pinned inside the per-run worktree: {log}"
    );
    let binary = world.runner_temp.join("sykli-review");
    assert!(
        binary.exists(),
        "the built binary is copied to $RUNNER_TEMP"
    );
    assert_eq!(fs::read_to_string(&binary).unwrap(), FAKE_REVIEW_BINARY);
    let remove = position(
        &log,
        &format!("git worktree remove --force {}", base_dir.display()),
    );
    assert!(remove > add, "the trap cleanup runs after the build: {log}");
    assert!(
        !base_dir.exists(),
        "the trap removed the per-run worktree on the way out"
    );

    // A manual dispatch names no base sha: it is resolved read-only through
    // the bounded `gh` read, so the trust boundary holds on that path too.
    let world = World::new("dispatch-base");
    let base_dir = per_run_worktree(&world, "777", "1");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("FAKE_GH_BASE", "cccc"),
            ("GITHUB_RUN_ID", "777"),
            ("GITHUB_RUN_ATTEMPT", "1"),
        ],
    );
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    let log = world.log();
    assert!(
        log.contains("gh pr view 332 --json baseRefOid --jq .baseRefOid"),
        "{log}"
    );
    assert!(log.contains("git cat-file -e cccc:src/pr.rs"), "{log}");
    assert!(
        log.contains(&format!(
            "git worktree add --detach {} cccc",
            base_dir.display()
        )),
        "{log}"
    );
    assert!(
        log.contains(&format!("cwd {}", base_dir.display())),
        "the dispatch build also runs inside the base worktree: {log}"
    );
    assert!(world.runner_temp.join("sykli-review").exists());
    assert!(!base_dir.exists(), "the trap removed the per-run worktree");

    // With no run id or attempt in the environment, the directory defaults
    // to the shell's PID — unique per run. Two runs in one world must name
    // different directories: a fixed-number default would collide on the
    // reused runner, the exact failure PR #178 fixed. Both halves of the
    // pin are needed: the shape assertion alone accepts a fixed "0-0"
    // (equal numerics), and the differ assertion alone accepts a default
    // fixed for only ONE of the two variables (the other still varies) —
    // together they pin "both default to the same per-run-varying value".
    let world = World::new("run-id-default");
    for _ in 0..2 {
        let out = world.run(&script, &[("PR_NUMBER", "332"), ("PR_BASE_SHA", "bbbb")]);
        assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    }
    let log = world.log();
    let paths = add_paths(&log);
    assert_eq!(paths.len(), 2, "two adds logged:\n{log}");
    let prefix = format!("{}/base-sykli-", world.runner_temp.display());
    for path in &paths {
        let suffix = path
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("unexpected worktree path {path:?} in:\n{log}"));
        let mut parts = suffix.split('-');
        let first = parts.next().unwrap_or("");
        let second = parts.next().unwrap_or("");
        assert!(
            !first.is_empty()
                && first.chars().all(|c| c.is_ascii_digit())
                && first == second
                && parts.next().is_none(),
            "the default dir is base-sykli-<pid>-<pid> (both default to the same PID), got {path:?} in:\n{log}"
        );
    }
    assert_ne!(
        paths[0], paths[1],
        "two runs must name different worktree dirs — a fixed default would collide on the reused runner:\n{log}"
    );

    // The build itself fails: the EXIT trap still removes the per-run
    // worktree and the build's exit code is preserved through it.
    let world = World::new("cargo-fails");
    let base_dir = per_run_worktree(&world, "12345", "2");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("PR_BASE_SHA", "bbbb"),
            ("GITHUB_RUN_ID", "12345"),
            ("GITHUB_RUN_ATTEMPT", "2"),
            ("FAKE_CARGO_EXIT", "1"),
        ],
    );
    assert_eq!(
        code(&out),
        1,
        "the build's exit code survives the trap: {}",
        text(&out.stderr)
    );
    let log = world.log();
    assert!(
        log.contains(&format!(
            "git worktree remove --force {}",
            base_dir.display()
        )),
        "the trap still cleans up after a failed build: {log}"
    );
    assert!(!base_dir.exists(), "the trap removed the per-run worktree");
    assert!(
        !world.runner_temp.join("sykli-review").exists(),
        "no binary is copied from a failed build"
    );

    // The build succeeds but produces no binary: fail closed with the W-5
    // message (PR #178), and the trap still cleans up.
    let world = World::new("no-binary");
    let base_dir = per_run_worktree(&world, "12345", "2");
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("PR_BASE_SHA", "bbbb"),
            ("GITHUB_RUN_ID", "12345"),
            ("GITHUB_RUN_ATTEMPT", "2"),
            ("FAKE_CARGO_NO_BIN", "1"),
        ],
    );
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("produced no sykli binary at"),
        "{}",
        text(&out.stderr)
    );
    let log = world.log();
    assert!(
        log.contains(&format!(
            "git worktree remove --force {}",
            base_dir.display()
        )),
        "the trap still cleans up on the fail-closed path: {log}"
    );
    assert!(!base_dir.exists(), "the trap removed the per-run worktree");
    assert!(!world.runner_temp.join("sykli-review").exists());
}

#[test]
fn git_identity_configures_the_note_author() {
    // git notes add commits, and a commit needs an identity the runner does
    // not provision.
    let world = World::new("identity");
    let out = world.run(&run_script("Git identity"), &[]);
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    let log = world.log();
    assert!(
        log.contains("git config user.name github-actions[bot]"),
        "{log}"
    );
    assert!(
        log.contains("git config user.email 41898282+github-actions[bot]@users.noreply.github.com"),
        "{log}"
    );
}

#[test]
fn fetch_notes_distinguishes_the_ref_present_absent_and_a_failed_lookup() {
    let script = run_script("Fetch the shared review notes");
    // The ref exists: it is fetched so earlier rounds are visible.
    let world = World::new("notes-present");
    let out = world.run(&script, &[("FAKE_GIT_LSREMOTE_EXIT", "0")]);
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    let log = world.log();
    assert!(
        log.contains("git ls-remote --exit-code origin refs/notes/sykli/review"),
        "{log}"
    );
    assert!(
        log.contains("git fetch origin +refs/notes/sykli/review:refs/notes/sykli/review"),
        "{log}"
    );
    assert!(
        text(&out.stdout).contains("fetched the shared review notes"),
        "{}",
        text(&out.stdout)
    );

    // The ref is absent: a first round, said on the log, not a failure, and
    // no fetch runs.
    let world = World::new("notes-absent");
    let out = world.run(&script, &[("FAKE_GIT_LSREMOTE_EXIT", "2")]);
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("first round"),
        "{}",
        text(&out.stdout)
    );
    assert!(
        !world.log().contains("git fetch"),
        "an absent ref is not fetched: {}",
        world.log()
    );

    // The lookup itself failed — a network error is not an absent ref: fail
    // closed, because a first-round review must not be published over a
    // lookup that failed, and no fetch runs.
    let world = World::new("notes-netfail");
    let out = world.run(&script, &[("FAKE_GIT_LSREMOTE_EXIT", "1")]);
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("ls-remote failed"),
        "{}",
        text(&out.stderr)
    );
    assert!(
        !world.log().contains("git fetch"),
        "a failed lookup fetches nothing: {}",
        world.log()
    );

    // The ref exists but the fetch fails: the step fails visibly.
    let world = World::new("notes-fetch-fails");
    let out = world.run(
        &script,
        &[
            ("FAKE_GIT_LSREMOTE_EXIT", "0"),
            ("FAKE_GIT_FETCH_EXIT", "1"),
        ],
    );
    assert_ne!(code(&out), 0, "a failed fetch must fail the step");
}

#[test]
fn preflight_fails_closed_when_the_reviewer_is_missing_or_broken() {
    let script = run_script("Preflight");
    // codex is not on PATH: the job installs nothing, so the runner user's
    // existing installation must be there.
    let world = World::new("no-codex");
    let out = world.run(&script, &[]);
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("codex is not on PATH"),
        "{}",
        text(&out.stderr)
    );

    // codex is on PATH but `codex --version` fails: a broken installation
    // fails closed, named.
    let world = World::new("broken-codex");
    world.with_codex();
    let out = world.run(&script, &[("FAKE_CODEX_VERSION_EXIT", "1")]);
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("'codex --version' failed"),
        "{}",
        text(&out.stderr)
    );
    assert!(
        world.log().contains("codex --version"),
        "the version check ran: {}",
        world.log()
    );
}

#[test]
fn preflight_fails_closed_without_a_usable_login() {
    let script = run_script("Preflight");
    // `jq` is linked into every world below on purpose: without it the
    // unusable-login scenarios would pass vacuously (command not found
    // reads the same as the filter rejecting the file), and only the real
    // filter running against the real file proves the check.
    // No auth file at all: the runner user needs an existing `codex login`.
    let world = World::new("no-auth-file");
    world.with_codex();
    world.with_jq();
    let out = world.run(&script, &[]);
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    let expected_path = world.home.join(".codex/auth.json");
    assert!(
        text(&out.stderr).contains("no codex auth file at"),
        "{}",
        text(&out.stderr)
    );
    assert!(
        text(&out.stderr).contains(&expected_path.display().to_string()),
        "the message names the path it checked: {}",
        text(&out.stderr)
    );

    // An empty auth file is not a login.
    let world = World::new("empty-auth-file");
    world.with_codex();
    world.with_jq();
    world.with_auth("");
    let out = world.run(&script, &[]);
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("is empty"),
        "{}",
        text(&out.stderr)
    );

    // Every content that is not a usable access_token fails closed: invalid
    // JSON, `{}`, `null`, metadata-only tokens, an empty token value, a
    // non-string token value. Account metadata alone never passes.
    for (name, content) in [
        ("invalid-json", "not json {"),
        ("empty-object", "{}"),
        ("null", "null"),
        ("metadata-only", r#"{"tokens":{"account_id":"abc"}}"#),
        ("empty-token", r#"{"tokens":{"access_token":""}}"#),
        ("non-string-token", r#"{"tokens":{"access_token":123}}"#),
        ("no-tokens", r#"{"user":"yair"}"#),
    ] {
        let world = World::new(name);
        world.with_codex();
        world.with_jq();
        world.with_auth(content);
        let out = world.run(&script, &[]);
        assert_eq!(code(&out), 2, "{name}: {}", text(&out.stderr));
        assert!(
            text(&out.stderr).contains("holds no usable access_token"),
            "{name}: {}",
            text(&out.stderr)
        );
    }

    // `CODEX_HOME` overrides the auth file's location, and a missing file
    // there is named with that path.
    let world = World::new("codex-home-missing");
    world.with_codex();
    world.with_jq();
    let codex_home = world.root.join("codex-home");
    let out = world.run(&script, &[("CODEX_HOME", codex_home.to_str().unwrap())]);
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains(&codex_home.join("auth.json").display().to_string()),
        "the message names the CODEX_HOME path: {}",
        text(&out.stderr)
    );
}

#[test]
fn preflight_passes_with_a_usable_login_and_never_echoes_it() {
    let script = run_script("Preflight");
    // A usable access_token passes; the token value is a canary that must
    // never appear in any output — the check reads no credential into the
    // log and calls no API. This scenario is the one that truly requires
    // the real `jq`: without it the check would fail closed on a usable
    // login too.
    let canary = "CANARY-token-value-9f27b";
    let world = World::new("usable-login");
    world.with_codex();
    world.with_jq();
    world.with_auth(&format!(r#"{{"tokens":{{"access_token":"{canary}"}}}}"#));
    let out = world.run(&script, &[]);
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("codex present and authenticated"),
        "{}",
        text(&out.stdout)
    );
    assert!(!text(&out.stdout).contains(canary));
    assert!(!text(&out.stderr).contains(canary));

    // The same through a `CODEX_HOME` override.
    let world = World::new("usable-login-codex-home");
    world.with_codex();
    world.with_jq();
    let codex_home = world.root.join("codex-home");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(
        codex_home.join("auth.json"),
        format!(r#"{{"tokens":{{"access_token":"{canary}"}}}}"#),
    )
    .unwrap();
    let out = world.run(&script, &[("CODEX_HOME", codex_home.to_str().unwrap())]);
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert!(!text(&out.stdout).contains(canary));
    assert!(!text(&out.stderr).contains(canary));
}

#[test]
fn review_propagates_the_command_exit_code() {
    let script = run_script("sykli review --pr");
    // A fine review of an unchanged head: the step exits 0, the command ran
    // before the head was re-read.
    let world = World::new("review-fine");
    world.with_review_binary();
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("EVENT_HEAD_SHA", "aaaa"),
            ("FAKE_GH_HEAD", "aaaa"),
            ("FAKE_REVIEW_EXIT", "0"),
        ],
    );
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    let log = world.log();
    let command = log.find("sykli-review review --pr 332").expect("{log}");
    let reread = log.find("gh pr view 332 --json headRefOid").expect("{log}");
    assert!(
        reread > command,
        "the head is re-read after the command: {log}"
    );

    // A blocking review and an errored one: the command's exit code is what
    // the step exits with — a dropped `|| code=$?` or a hard-coded exit
    // fails here — and the head is still re-read after the failed command
    // (under the runner's `bash -e` a bare failing command would exit
    // before the re-check, which is exactly what `|| code=$?` prevents).
    for (name, review_exit) in [("blocking", "1"), ("error", "2")] {
        let world = World::new(name);
        world.with_review_binary();
        let out = world.run(
            &script,
            &[
                ("PR_NUMBER", "332"),
                ("EVENT_HEAD_SHA", "aaaa"),
                ("FAKE_GH_HEAD", "aaaa"),
                ("FAKE_REVIEW_EXIT", review_exit),
            ],
        );
        assert_eq!(
            code(&out),
            review_exit.parse::<i32>().unwrap(),
            "{name}: {}",
            text(&out.stderr)
        );
        assert!(
            world.log().contains("gh pr view 332 --json headRefOid"),
            "{name}: the head is re-read even after a failed review: {}",
            world.log()
        );
    }

    // A manual dispatch names no event head: no re-read happens and the
    // command's code is still propagated.
    let world = World::new("review-dispatch");
    world.with_review_binary();
    let out = world.run(&script, &[("PR_NUMBER", "332"), ("FAKE_REVIEW_EXIT", "1")]);
    assert_eq!(code(&out), 1, "{}", text(&out.stderr));
    assert!(
        !world.log().contains("gh "),
        "a dispatch re-reads nothing: {}",
        world.log()
    );
}

#[test]
fn review_fails_closed_when_the_head_moves_or_cannot_be_reread() {
    let script = run_script("sykli review --pr");
    // The pull request moved while the run worked: even a fine review must
    // not leave a check that vouches for a commit nobody reviewed.
    let world = World::new("moved-mid-review");
    world.with_review_binary();
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("EVENT_HEAD_SHA", "aaaa"),
            ("FAKE_GH_HEAD", "bbbb"),
            ("FAKE_REVIEW_EXIT", "0"),
        ],
    );
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("moved while this run worked"),
        "{}",
        text(&out.stderr)
    );

    // The head cannot be re-read after the review: fail closed, never
    // attach the check to an unverified head.
    let world = World::new("reread-netfail");
    world.with_review_binary();
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("EVENT_HEAD_SHA", "aaaa"),
            ("FAKE_GH_HEAD_EXIT", "1"),
            ("FAKE_REVIEW_EXIT", "0"),
        ],
    );
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("cannot be re-read"),
        "{}",
        text(&out.stderr)
    );

    // The review failed AND the head moved: the re-check still runs and
    // fails closed over the failed review — the step says the head moved
    // (exit 2), never attaches the review's own code to an unreviewed head.
    let world = World::new("failed-and-moved");
    world.with_review_binary();
    let out = world.run(
        &script,
        &[
            ("PR_NUMBER", "332"),
            ("EVENT_HEAD_SHA", "aaaa"),
            ("FAKE_GH_HEAD", "bbbb"),
            ("FAKE_REVIEW_EXIT", "1"),
        ],
    );
    assert_eq!(code(&out), 2, "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("moved while this run worked"),
        "{}",
        text(&out.stderr)
    );
}
