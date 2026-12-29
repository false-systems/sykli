//! Hermetic world for the pull request commands (WP-13 slice 1): a bare
//! `origin.git` in a temporary directory with a pull request ref pushed to
//! it, a clone of it, a fake `gh` on PATH that logs its argv and answers
//! canned JSON, and a fake `codex` reviewer installed outside every
//! temporary directory ( `sykli review` refuses one inside). No real GitHub
//! and no real pull request is ever touched: the remote is a local bare
//! repository and `gh` is a script.
//!
//! Shared by `tests/pr.rs` and the drift test in `tests/contracts.rs`, which
//! use different parts of it.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Passes while `file.txt` says `ok`; no `land`, so no owner's word is asked.
pub const CONTRACT: &str = r#"{"schema":"sykli-contract.v1","tasks":[{"name":"check","run":"grep -q ok file.txt","inputs":["file.txt"]}]}"#;

/// The same contract asking a person's word for `file.txt`.
pub const CONTRACT_PERSON: &str = r#"{"schema":"sykli-contract.v1","tasks":[{"name":"check","run":"grep -q ok file.txt","inputs":["file.txt"]}],"land":{"review":"required","person":["file.txt"]}}"#;

/// A reviewer as `sykli review` starts `codex`: it takes its whole prompt,
/// writes its reply to the file `-o` names, and exits as told. It answers as
/// its prompt tells it to: the `REVIEW:` line of the reply it was given gets
/// the token the prompt shows. (Same shape as the reviewer in tests/push.rs.)
pub const REVIEWER: &str = r#"#!/bin/sh
prompt="${FAKE_PROMPT:-$FAKE_CALLS.prompt}"
cat > "$prompt"
echo called >> "$FAKE_CALLS"
echo "the reviewer's own chatter" >&2
while [ $# -gt 0 ]; do
  if [ "$1" = "-o" ]; then out="$2"; fi
  shift
done
token=$(grep -o '`REVIEW [0-9a-f]*: fine`' "$prompt" | tail -n 1 | sed 's/`REVIEW \([0-9a-f]*\):.*/\1/')
if [ -n "${FAKE_RAW-}" ]; then token_part=""; else token_part=" $token"; fi
printf '%b\n' "${FAKE_REPLY-REVIEW: fine}" | sed "s/^REVIEW:/REVIEW$token_part:/" > "$out"
exit "${FAKE_EXIT:-0}"
"#;

/// A fake `gh`: logs every argv, answers the canned JSON files in
/// `FAKE_GH_DIR`, saves a posted comment body to `last-comment.txt`, and
/// fails when told (`FAKE_GH_VIEW_EXIT`, `FAKE_GH_COMMENT_EXIT`,
/// `FAKE_GH_API_EXIT`, or `FAKE_GH_FAIL_ON_CALL`). Anything unexpected is
/// refused, so a call the code did not make fails loud.
pub const GH: &str = r#"#!/bin/sh
n=$(cat "$FAKE_GH_DIR/count" 2>/dev/null || echo 0)
n=$((n+1))
echo "$n" > "$FAKE_GH_DIR/count"
{
  echo "call $n: gh $*"
} >> "$FAKE_GH_LOG"
if [ "$1" = "--repo" ]; then
  echo "repo: $2" >> "$FAKE_GH_LOG"
  REPO_WAS=1
  shift 2
fi
if [ -n "${FAKE_GH_FAIL_ON_CALL:-}" ] && [ "$n" -eq "$FAKE_GH_FAIL_ON_CALL" ]; then
  echo "fake gh: failing call $n as told" >&2
  exit 1
fi
case "$1 $2" in
  "pr view")
    views=$(cat "$FAKE_GH_DIR/views" 2>/dev/null || echo 0)
    views=$((views+1))
    echo "$views" > "$FAKE_GH_DIR/views"
    if [ -n "${FAKE_GH_REPLACE_NOTE:-}" ]; then
      # Simulate a concurrent review replacing the note on the reviewed
      # tree while this run builds its verdict comment: flip the kept
      # record's level fine->blocking (review finding 2026-12-29). Before
      # any note exists the list is empty and this is a no-op.
      tree=$(/usr/bin/git notes --ref refs/notes/sykli/review list 2>/dev/null | awk 'NR==1 {print $2}')
      if [ -n "$tree" ]; then
        /usr/bin/git notes --ref refs/notes/sykli/review show "$tree" 2>/dev/null \
          | sed 's/"level": "fine"/"level": "blocking"/' \
          | /usr/bin/git notes --ref refs/notes/sykli/review add -f -F - "$tree" 2>/dev/null
      fi
    fi
    if [ -n "${FAKE_GH_SECOND_HEAD:-}" ] && [ "$views" -ge 2 ]; then
      sed "s/\"headRefOid\":\"[0-9a-f]*\"/\"headRefOid\":\"$FAKE_GH_SECOND_HEAD\"/; s/\"headRefOid\": \"[0-9a-f]*\"/\"headRefOid\": \"$FAKE_GH_SECOND_HEAD\"/" "$FAKE_GH_DIR/pr-view.json"
    else
      cat "$FAKE_GH_DIR/pr-view.json"
    fi
    exit "${FAKE_GH_VIEW_EXIT:-0}"
    ;;
  "pr comment")
    shift 3
    if [ "$1" = "--body" ]; then
      printf '%s' "$2" > "$FAKE_GH_DIR/last-comment.txt"
    fi
    echo "https://github.com/false-systems/sykli/pull/332#issuecomment-1"
    exit "${FAKE_GH_COMMENT_EXIT:-0}"
    ;;
  "api repos/"*)
    # The installed gh api rejects --repo (review finding 2026-12-29); the
    # fake refuses it too, so a regression to passing it fails loud.
    if [ -n "$REPO_WAS" ]; then
      echo "unknown flag: --repo" >&2
      exit 2
    fi
    case "$2" in
      */git/commits/*)
        cat "$FAKE_GH_DIR/commit.json"
        exit "${FAKE_GH_API_EXIT:-0}"
        ;;
      */check-runs*)
        cat "$FAKE_GH_DIR/check-runs.json"
        exit "${FAKE_GH_API_EXIT:-0}"
        ;;
    esac
    ;;
esac
echo "fake gh: unexpected args: $*" >&2
exit 3
"#;

pub const REVIEWS: &str = "refs/notes/sykli/review";
pub const ADVISORY: &str = "refs/notes/sykli/review-advisory";
pub const APPROVALS: &str = "refs/notes/sykli/approval";

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
    text(&out.stdout).trim().to_owned()
}

pub fn identify(root: &Path) {
    git(root, &["config", "user.name", "Widget Test"]);
    git(root, &["config", "user.email", "widget@example.invalid"]);
    git(root, &["config", "commit.gpgsign", "false"]);
}

pub fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "--all"]);
    git(root, &["commit", "--quiet", "--no-verify", "-m", message]);
    git(root, &["rev-parse", "HEAD"])
}

/// A directory of the test's own where the reviewer and the fake `gh` are
/// installed, outside every temporary directory, since `sykli review`
/// refuses a reviewer in one: under Cargo's target directory, or, where that
/// is itself in a temporary directory (`CARGO_TARGET_DIR=/tmp/...`), under
/// the user's cache directory. Removed by `World::done`.
pub fn installed_bin(name: &str) -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|cache| cache.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")));
    let bases = [
        Some(PathBuf::from(env!("CARGO_TARGET_TMPDIR"))),
        cache.map(|cache| cache.join("sykli-tests")),
    ];
    for base in bases.into_iter().flatten() {
        fs::create_dir_all(&base).unwrap();
        if !temporary(&fs::canonicalize(&base).unwrap()) {
            let bin = base.join(format!("sykli-pr-bin-{name}"));
            fs::create_dir_all(&bin).unwrap();
            return bin;
        }
    }
    panic!(
        "no directory outside a temporary one to install the test reviewer in: both \
         CARGO_TARGET_TMPDIR and the user's cache directory are in one"
    );
}

/// Whether `path` (resolved) is in a temporary directory, as `sykli review`
/// counts them.
pub fn temporary(path: &Path) -> bool {
    let mut places = vec![std::env::temp_dir()];
    places.extend(
        [
            "/tmp",
            "/private/tmp",
            "/var/tmp",
            "/private/var/tmp",
            "/var/folders",
            "/private/var/folders",
        ]
        .map(PathBuf::from),
    );
    places.into_iter().any(|place| {
        path.starts_with(&place)
            || fs::canonicalize(&place).is_ok_and(|resolved| path.starts_with(resolved))
    })
}

fn plant(bin: &Path) {
    fs::create_dir_all(bin).unwrap();
    for (name, script) in [("codex", REVIEWER), ("gh", GH)] {
        fs::write(bin.join(name), script).unwrap();
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// A bare `origin.git` whose `main` holds the contract and a passing
/// `file.txt`, a clone `work` on branch `pr-work` one commit ahead with the
/// head pushed to `refs/pull/332/head`, and the canned `gh` answers written.
pub struct World {
    pub dir: PathBuf,
    pub work: PathBuf,
    bin: PathBuf,
    path: std::ffi::OsString,
    pub gh_dir: PathBuf,
    number: u64,
}

impl World {
    pub fn new(name: &str) -> Self {
        Self::with(name, CONTRACT, "ok two\n")
    }

    pub fn with(name: &str, contract: &str, change: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("sykli-pr-{name}-{nonce}"));
        let work = dir.join("work");
        let gh_dir = dir.join("gh");
        let bin = installed_bin(&format!("{name}-{nonce}"));
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&gh_dir).unwrap();
        plant(&bin);
        // The reviewer script, the fake gh, the binary under test, and the
        // system's git and sh: no agent or gh a machine happens to have
        // installed is ever started.
        let sykli = Path::new(env!("CARGO_BIN_EXE_sykli")).parent().unwrap();
        let path = std::env::join_paths([
            bin.as_path(),
            sykli,
            Path::new("/usr/bin"),
            Path::new("/bin"),
        ])
        .unwrap();
        git(
            &dir,
            &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
        );
        git(&work, &["init", "--quiet", "-b", "main"]);
        identify(&work);
        git(&work, &["remote", "add", "origin", "../origin.git"]);
        // origin names the GitHub repository (so `gh --repo` is pinned from
        // it, as in a real clone), rewritten to the local bare repository so
        // no test ever touches the network.
        git(
            &work,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/false-systems/sykli",
            ],
        );
        let origin = dir.join("origin.git");
        git(
            &work,
            &[
                "config",
                &format!("url.{}.insteadOf", origin.display()),
                "https://github.com/false-systems/sykli",
            ],
        );
        fs::write(work.join("sykli.json"), contract).unwrap();
        fs::write(work.join("file.txt"), "ok one\n").unwrap();
        let world = World {
            dir,
            work,
            bin,
            path,
            gh_dir,
            number: 332,
        };
        let out = world.sykli(&["lock", "sykli.json"], &[]);
        assert!(out.status.success(), "lock: {}", text(&out.stderr));
        commit(&world.work, "fixture");
        git(&world.work, &["push", "--quiet", "origin", "main"]);
        git(&world.work, &["fetch", "--quiet", "origin"]);
        git(&world.work, &["checkout", "--quiet", "-b", "pr-work"]);
        fs::write(world.work.join("file.txt"), change).unwrap();
        commit(&world.work, "change");
        // The pull request's head ref, as GitHub keeps it.
        git(
            &world.work,
            &[
                "push",
                "--quiet",
                "origin",
                &format!("HEAD:refs/pull/{}/head", world.number),
            ],
        );
        world.write_pr_view(false);
        world.set_check_runs(
            r#"{"total_count":1,"check_runs":[{"name":"Gate","status":"completed","conclusion":"success"}]}"#,
        );
        world.write_commit_json();
        world
    }

    fn write_pr_view(&self, cross: bool) {
        let view = serde_json::json!({
            "number": self.number,
            "state": "OPEN",
            "baseRefName": "main",
            "baseRefOid": self.base(),
            "headRefOid": self.head(),
            "isCrossRepository": cross,
            "url": format!("https://github.com/false-systems/sykli/pull/{}", self.number),
        });
        fs::write(
            self.gh_dir.join("pr-view.json"),
            serde_json::to_string(&view).unwrap(),
        )
        .unwrap();
    }

    fn write_commit_json(&self) {
        let commit = serde_json::json!({"tree": {"sha": self.head_tree()}});
        fs::write(
            self.gh_dir.join("commit.json"),
            serde_json::to_string(&commit).unwrap(),
        )
        .unwrap();
    }

    pub fn set_cross(&self, cross: bool) {
        self.write_pr_view(cross);
    }

    pub fn set_check_runs(&self, json: &str) {
        fs::write(self.gh_dir.join("check-runs.json"), json).unwrap();
    }

    /// Rewrite the canned answers from the repository as it stands now
    /// (after the base moved, say).
    pub fn refresh(&self) {
        self.write_pr_view(false);
        self.write_commit_json();
    }

    pub fn sykli(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(&self.work)
            .env("PATH", &self.path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FAKE_CALLS", self.dir.join("calls"))
            .env("FAKE_GH_LOG", self.dir.join("gh-log"))
            .env("FAKE_GH_DIR", &self.gh_dir)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    pub fn head(&self) -> String {
        git(&self.work, &["rev-parse", "HEAD"])
    }

    pub fn head_tree(&self) -> String {
        git(&self.work, &["rev-parse", "HEAD^{tree}"])
    }

    pub fn base(&self) -> String {
        git(&self.dir.join("origin.git"), &["rev-parse", "main"])
    }

    pub fn origin(&self) -> PathBuf {
        self.dir.join("origin.git")
    }

    /// The notes refs the remote holds.
    pub fn remote_notes(&self) -> String {
        git(
            &self.origin(),
            &["for-each-ref", "--format=%(refname)", "refs/notes/"],
        )
    }

    /// The review note the remote holds on `tree`, if any.
    pub fn remote_note(&self, tree: &str) -> Option<String> {
        let out = Command::new("git")
            .args(["notes", "--ref", REVIEWS, "show", tree])
            .current_dir(self.origin())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        out.status.success().then(|| text(&out.stdout))
    }

    pub fn local_note(&self, tree: &str) -> Option<String> {
        self.local_note_in(REVIEWS, tree)
    }

    pub fn local_note_in(&self, notes: &str, tree: &str) -> Option<String> {
        let out = Command::new("git")
            .args(["notes", "--ref", notes, "show", tree])
            .current_dir(&self.work)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        out.status.success().then(|| text(&out.stdout))
    }

    /// What `sykli approve` records, written as a note by hand.
    pub fn approve_as_a_person(&self, base: &str) {
        let note = serde_json::json!({
            "schema": "sykli-approval.v1", "tree": self.head_tree(), "head": self.head(),
            "base": base, "why": "read it", "by": "Widget Test <widget@example.invalid>",
            "at": 1,
        });
        let file = self.dir.join("approval.json");
        fs::write(&file, note.to_string()).unwrap();
        git(
            &self.work,
            &[
                "notes",
                "--ref",
                APPROVALS,
                "add",
                "-f",
                "-F",
                file.to_str().unwrap(),
                &self.head_tree(),
            ],
        );
    }

    pub fn gh_log(&self) -> String {
        fs::read_to_string(self.dir.join("gh-log")).unwrap_or_default()
    }

    pub fn last_comment(&self) -> String {
        fs::read_to_string(self.gh_dir.join("last-comment.txt")).unwrap_or_default()
    }

    /// How many times the reviewer was started.
    pub fn reviews(&self) -> usize {
        fs::read_to_string(self.dir.join("calls")).map_or(0, |calls| calls.lines().count())
    }

    /// Another clone of the remote, with its own identity. A clone does not
    /// fetch notes, so it sees no review unless notes are fetched.
    pub fn clone(&self, name: &str) -> PathBuf {
        git(&self.dir, &["clone", "--quiet", "origin.git", name]);
        let other = self.dir.join(name);
        identify(&other);
        // The clone names the GitHub repository too (rewritten to the local
        // bare repository), as a real clone of it would: the commands pin
        // `--repo` from the URL and refuse a local-path remote.
        git(
            &other,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/false-systems/sykli",
            ],
        );
        let origin = self.dir.join("origin.git");
        git(
            &other,
            &[
                "config",
                &format!("url.{}.insteadOf", origin.display()),
                "https://github.com/false-systems/sykli",
            ],
        );
        other
    }

    /// `sykli` run in another clone of this world.
    pub fn sykli_in(&self, root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(root)
            .env("PATH", &self.path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FAKE_CALLS", self.dir.join("calls"))
            .env("FAKE_GH_LOG", self.dir.join("gh-log"))
            .env("FAKE_GH_DIR", &self.gh_dir)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// Plant a `git` wrapper that answers `git version` with `version` and
    /// delegates everything else to the real git, so a test can pin
    /// version-dependent behavior (review finding 2026-12-29: the no-lazy-
    /// fetch guard is only honored by git 2.45+).
    pub fn plant_git_version(&self, version: &str) {
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = version ]; then\n  echo \"git version {version}\"\n  exit 0\nfi\nexec /usr/bin/git \"$@\"\n"
        );
        fs::write(self.bin.join("git"), script).unwrap();
        fs::set_permissions(self.bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Plant a `git` wrapper that simulates a concurrent review: when a
    /// push publishing `refs/notes/sykli/review` happens, the wrapper first
    /// replaces the local review note on the annotated tree with the same
    /// record but the opposite verdict (`fine` becomes `blocking`), then
    /// delegates the push to the real git. A run that does not read its note
    /// back after publishing comments the other review's verdict while
    /// returning its own exit code (review finding 2026-12-29).
    pub fn plant_git_replacing_the_note_on_push(&self) {
        let script = "#!/bin/sh\n\
                      if [ \"$1\" = push ]; then\n\
                      case \"$*\" in\n\
                      *refs/notes/sykli/review*)\n\
                      tree=$(/usr/bin/git notes --ref refs/notes/sykli/review list | awk 'NR==1 {print $2}')\n\
                      if [ -n \"$tree\" ]; then\n\
                      /usr/bin/git notes --ref refs/notes/sykli/review show \"$tree\" \\\n\
                      | sed 's/\"level\": \"fine\"/\"level\": \"blocking\"/' \\\n\
                      | /usr/bin/git notes --ref refs/notes/sykli/review add -f -F - \"$tree\"\n\
                      fi\n\
                      ;;\n\
                      esac\n\
                      fi\n\
                      exec /usr/bin/git \"$@\"\n";
        fs::write(self.bin.join("git"), script).unwrap();
        fs::set_permissions(self.bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn done(self) {
        let _ = fs::remove_dir_all(&self.dir);
        let _ = fs::remove_dir_all(&self.bin);
    }
}

pub fn exit(out: &Output, code: i32) {
    assert_eq!(
        out.status.code(),
        Some(code),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// The happy path the contract fixtures are captured from: CI pending, a
/// fine review published and commented (the comment snapshots the gate as
/// unproven — no run of the head has happened yet at comment time), then a
/// passing run of the head (gate proven). Returns the world, the emitted
/// status document and the posted comment.
pub fn happy_path(name: &str) -> (World, serde_json::Value, String) {
    let world = World::new(name);
    world.set_check_runs(
        r#"{"total_count":1,"check_runs":[{"name":"Gate","status":"in_progress","conclusion":null}]}"#,
    );
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 0);
    let comment = world.last_comment();
    let out = world.sykli(&["run", "sykli.json"], &[]);
    exit(&out, 0);
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    (world, document, comment)
}
