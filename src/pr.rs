//! `sykli review --pr N` and `sykli status --pr N --json` (WP-13 slice 1,
//! ratified 2026-12-29, W-2…W-5 plus the owner's fold-in of the same day:
//! PR context for agents).
//!
//! `review --pr N` resolves the pull request's head git-natively (a bounded
//! fetch of `refs/pull/N/head`), reviews base…head exactly like a local
//! review — the same harness, in a detached worktree of its own at the head,
//! the same `sykli-review.v1` note on the head tree — publishes the note to
//! the shared `refs/notes/sykli/review` (W-5) and posts the verdict as one
//! parseable PR comment (W-3, `sykli-verdict-comment.v1`). A cross-repository
//! (fork) PR is advisory-only (W-4): no comment, no publication, said on
//! stderr, and a blocking verdict still exits non-zero so the workflow check
//! fails visibly. Everything fail-closed (W-5): an unresolvable head, a
//! failed review, a failed publication or a failed comment exits 2 and says
//! so; nothing silently passes.
//!
//! `status --pr N --json` is read-only: it fetches nothing and writes
//! nothing. It resolves head and base through bounded `gh` reads, reads the
//! note on the head tree from this clone's `refs/notes/sykli/review` (and
//! from no other ref), judges the gate from this clone's kept receipts when
//! the head commit is here, reads CI through a bounded `gh` read, and emits
//! one `sykli-status-pr.v1` document with a `missing` list of what still
//! blocks landing. What cannot be judged reads `unknown` with a warning,
//! never a guessed value.
//!
//! Every subprocess is bounded: `gh` gets `GH_WAITS`, a fetch `FETCH_WAITS`,
//! a worktree add or remove `WORKTREE_WAITS`, each with the shared output
//! cap, killed and reaped on timeout or over-cap (WP-11; the 10 s one-shot
//! git bound is for reads, these are network and checkout pace).

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use serde::Deserialize;
use sykli::{Contract, Land};

use crate::child;
use crate::review::{self, Level, Record};
use crate::{hook, land, repo};

/// Deadline for one `gh` call (30 s): network pace, bounded like every
/// child here.
const GH_WAITS: Duration = Duration::from_secs(30);
/// Deadline for fetching the pull request's refs (60 s): network pace.
const FETCH_WAITS: Duration = Duration::from_secs(60);
/// Deadline for adding or removing the review worktree (120 s): checkout
/// pace.
const WORKTREE_WAITS: Duration = Duration::from_secs(120);

/// The status document this module emits.
pub(crate) const SCHEMA: &str = "sykli-status-pr.v1";
/// The verdict comment's marker pair (`sykli-verdict-comment.v1`).
pub(crate) const COMMENT_MARK: &str = "sykli-verdict:v1";

/// The `missing` tokens, in the order the document and the comment list
/// them.
pub(crate) const MISSING_ORDER: [&str; 4] = ["owner-word", "re-review", "gate", "ci"];

/// Where an advisory-only review of a fork pull request is kept: never the
/// shared review ref, so a gated push can never share it as landing
/// evidence (WP-13 W-4; review finding 2026-12-29).
pub(crate) const ADVISORY_NOTES: &str = "refs/notes/sykli/review-advisory";

/// One bounded `gh` call at `root`: no stdin, output capped, killed and
/// reaped on timeout or over-cap. A non-zero exit is an error saying what
/// `gh` said; the answer is decoded strictly — it is JSON or a verdict
/// line a consumer parses, never a lossy string. `slug` pins the repository
/// (`--repo owner/name`, from the URL of the remote the command works
/// against), so a multi-remote clone never lets `gh` pick another
/// repository's pull request. Only for `gh pr` commands: the installed
/// `gh api` rejects `--repo` (review finding 2026-12-29) — api calls go
/// through `gh_api`, which names the repository in the endpoint instead.
fn gh(root: &Path, slug: &str, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("gh");
    command.current_dir(root);
    command.args(["--repo", slug]);
    command.args(args);
    let output = child::output_bounded_within(&mut command, "gh", GH_WAITS)?;
    if !output.status.success() {
        return Err(format!(
            "gh {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(repo::strict(&output.stdout, "gh's answer")?
        .trim()
        .to_string())
}

/// One bounded `gh api` call: the endpoint is built from the pinned slug
/// (`repos/owner/name/...`), never from an answer `gh` gave, and `--repo`
/// is not passed — the installed `gh api` rejects it (review finding
/// 2026-12-29).
fn gh_api(root: &Path, slug: &str, endpoint: &str) -> Result<String, String> {
    let (owner, name) = slug
        .split_once('/')
        .ok_or_else(|| format!("{slug:?} is not an owner/name slug"))?;
    gh_no_repo(root, &["api", &format!("repos/{owner}/{name}/{endpoint}")])
}

/// `gh` without `--repo`: only for `gh api`, whose endpoint already names
/// the repository.
fn gh_no_repo(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("gh");
    command.current_dir(root).args(args);
    let output = child::output_bounded_within(&mut command, "gh", GH_WAITS)?;
    if !output.status.success() {
        return Err(format!(
            "gh {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(repo::strict(&output.stdout, "gh's answer")?
        .trim()
        .to_string())
}

/// The `owner/name` a GitHub URL names, parsed as `tend` parses it; None
/// when the URL is not a recognized GitHub form. The URL itself is never
/// echoed in a message: a configured URL can carry embedded credentials
/// (review finding 2026-12-29).
fn slug_of_url(url: &str) -> Option<String> {
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))?;
    let path = path.trim_end_matches('/');
    let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    (valid(owner) && valid(name)).then(|| format!("{owner}/{name}"))
}

/// The GitHub repository a remote's fetch URL names (`owner/name`). A URL
/// that is not a recognized GitHub form (a local path, an SSH alias,
/// another host) is refused, not fallen back from: letting `gh` pick the
/// repository itself can answer another repository's pull request (review
/// finding 2026-12-29).
fn github_slug(root: &Path, remote: &str) -> Result<String, String> {
    let url = review::git_identity(root, &["config", "--get", &format!("remote.{remote}.url")])
        .map_err(|error| format!("remote {remote:?} has no URL: {error}"))?;
    slug_of_url(&url).ok_or_else(|| {
        format!("remote {remote:?} is not a recognized GitHub URL: refusing to let gh pick the repository itself")
    })
}

/// Publication pushes to the remote NAME, which git resolves through
/// `remote.<name>.pushurl` when one is set: a pushurl naming another
/// repository would send the review notes there while the command reports
/// delivery on the pull request's own repository (review finding
/// 2026-12-29). Refuse when a pushurl is set and does not name the same
/// repository as the fetch URL the slug was pinned from. An unset pushurl
/// is not an error — git then pushes to the fetch URL; the fetch URL was
/// read successfully above, so a read error here means the key is absent.
/// Publication pushes to the remote NAME, which git resolves through
/// `remote.<name>.pushurl` when one is set: a pushurl naming another
/// repository would send the review notes there while the command reports
/// delivery on the pull request's own repository (review finding
/// 2026-12-29). pushurl is multi-valued and git pushes to ALL of them,
/// so every configured value is checked, not just the last (`--get` would
/// return only the last and let a matching one conceal another
/// destination). Refuse when any pushurl does not name the same repository
/// as the fetch URL the slug was pinned from. An unset pushurl is not an
/// error — git then pushes to the fetch URL; the fetch URL was read
/// successfully above, so a read error here means the key is absent.
fn verify_push_url(root: &Path, remote: &str, slug: &str) -> Result<(), String> {
    let push = match review::git_identity(
        root,
        &["config", "--get-all", &format!("remote.{remote}.pushurl")],
    ) {
        Ok(push) => push,
        Err(_) => return Ok(()),
    };
    for url in push.lines() {
        match slug_of_url(url) {
            Some(push_slug) if push_slug == slug => {}
            _ => {
                return Err(format!(
                    "remote {remote:?} has a pushurl that does not name the same repository as its fetch URL: refusing to publish the review notes there"
                ));
            }
        }
    }
    Ok(())
}

/// A bounded git call at `root` with its own deadline (a fetch, a worktree
/// add or remove), saying what git said on failure.
fn git_within(root: &Path, args: &[&str], waits: Duration, who: &str) -> Result<(), String> {
    let mut command = repo::git_command();
    command.current_dir(root).env("LC_ALL", "C").args(args);
    let output = child::output_bounded_within(&mut command, who, waits)?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// Whether `id` is an object id (40 or 64 hex digits), as `land::kept`
/// judges the ids a note names.
fn object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// What `gh pr view` answers, the fields both commands need.
#[derive(Debug, Clone, Deserialize)]
struct PrView {
    number: u64,
    state: String,
    #[serde(rename = "baseRefName")]
    base_ref_name: String,
    #[serde(rename = "baseRefOid")]
    base_oid: String,
    #[serde(rename = "headRefOid")]
    head_oid: String,
    #[serde(rename = "isCrossRepository")]
    cross_repository: Option<bool>,
}

/// The pull request as one bounded `gh` read reports it, validated:
/// the number asked for, an open PR, object ids for head and base, a base
/// branch name git accepts. Any failure is said, never guessed. `state` is
/// compared case-insensitively: `gh pr view --json state` answers the
/// GraphQL enum (`OPEN`), not a lowercase word.
fn pr_view(root: &Path, slug: &str, number: u64) -> Result<PrView, String> {
    let asked = number.to_string();
    let raw = gh(
        root,
        slug,
        &[
            "pr",
            "view",
            &asked,
            "--json",
            "number,state,baseRefName,baseRefOid,headRefOid,isCrossRepository",
        ],
    )?;
    let view: PrView = serde_json::from_str(&raw)
        .map_err(|error| format!("gh pr view {asked} answered unreadably: {error}"))?;
    if view.number != number {
        return Err(format!(
            "gh pr view {asked} answered for PR #{}",
            view.number
        ));
    }
    if !view.state.eq_ignore_ascii_case("open") {
        return Err(format!("PR #{asked} is {}, not open", view.state));
    }
    for (what, oid) in [("base", &view.base_oid), ("head", &view.head_oid)] {
        if !object_id(oid) {
            return Err(format!(
                "gh pr view {asked} names a {what} that is no object id: {oid:?}"
            ));
        }
    }
    if !repo::branch_name(&view.base_ref_name) {
        return Err(format!(
            "gh pr view {asked} names a base branch git refuses: {:?}",
            view.base_ref_name
        ));
    }
    Ok(view)
}

/// The pull request's refs as one bounded fetch brings them in: the head
/// under `refs/sykli/pr/N/head` (sykli's own namespace; no branch of the
/// person's is touched) and the base branch under its remote-tracking ref.
/// The fetched oids are cross-checked against what `gh` reported: a PR that
/// moved during resolution is refused, never reviewed half-resolved.
struct Fetched {
    base_ref: String,
}

fn fetch_pr(root: &Path, remote: &str, view: &PrView) -> Result<Fetched, String> {
    let asked = view.number.to_string();
    let head_ref = format!("refs/sykli/pr/{asked}/head");
    let base_ref = format!("refs/remotes/{remote}/{}", view.base_ref_name);
    let head_spec = format!("+refs/pull/{asked}/head:{head_ref}");
    let base_spec = format!("+refs/heads/{}:{base_ref}", view.base_ref_name);
    git_within(
        root,
        &["fetch", "--no-tags", remote, &head_spec, &base_spec],
        FETCH_WAITS,
        "git fetch",
    )?;
    let head = review::git_identity(root, &["rev-parse", &head_ref])?;
    let base = review::git_identity(root, &["rev-parse", &base_ref])?;
    if head != view.head_oid {
        return Err(format!(
            "PR #{asked} moved during resolution (fetched head {head}, gh reported {}): re-run",
            view.head_oid
        ));
    }
    if base != view.base_oid {
        return Err(format!(
            "PR #{asked} base moved during resolution (fetched {base}, gh reported {}): re-run",
            view.base_oid
        ));
    }
    Ok(Fetched { base_ref })
}

/// `sykli review --pr N [--remote NAME]`: review the pull request's head
/// and deliver the verdict. Exit 0 fine or look, 1 blocking, 2 no review or
/// no delivery happened — never a silent pass.
/// No implicit lazy fetch for the pull request commands. In a partial
/// clone, a git read of a missing object would otherwise fetch it from the
/// promisor remote and write it into the object database — a silent network
/// write inside a command whose contract is read-only (`status --pr`) or
/// whose only writes are the declared ones (`review --pr`). Git honouring
/// GIT_NO_LAZY_FETCH (2.45+; older gits ignore the variable) turns such a
/// read into a said error instead; explicit fetches and pushes are
/// unaffected. Set at command entry, before any child process or thread
/// exists in this process.
fn forbid_lazy_fetch() {
    // SAFETY: called at command entry, before this process has spawned any
    // child or thread, so no concurrent environment access can occur.
    unsafe { std::env::set_var("GIT_NO_LAZY_FETCH", "1") };
}

/// A git boolean value: true, yes, on and 1 (any case) are true; a bare
/// key with no value reads as true. Everything else is false.
fn git_boolean(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
        || value.eq_ignore_ascii_case("yes")
        || value.eq_ignore_ascii_case("on")
        || value == "1"
}

/// Enter the repository root before any work, and refuse a partial clone
/// on a git too old to honor GIT_NO_LAZY_FETCH. The contract and its
/// declared inputs are resolved against the working directory, so a command
/// invoked from a subdirectory would otherwise select a different contract
/// and judge kept receipts against the wrong input paths (review finding
/// 2026-12-29). The repository is discovered from the invocation directory
/// first, so `--remote` and the pull request mean the same repository
/// wherever the command is invoked from. On a git older than 2.45 the
/// no-lazy-fetch variable is ignored, and a read of a missing object would
/// silently fetch it into the object database — a silent network write
/// inside a read-only command — so a partial clone is refused there rather
/// than silently violating the contract.
fn enter(repository: &repo::Repository) -> Result<(), String> {
    std::env::set_current_dir(&repository.root).map_err(|error| {
        format!(
            "cannot enter the repository at {}: {error}",
            repository.root.display()
        )
    })?;
    let root = repository.root.as_path();
    let partial = review::git_identity(root, &["config", "--get", "extensions.partialclone"])
        .is_ok()
        || review::git_identity(
            root,
            &["config", "--get-regexp", "^remote\\..*\\.promisor$"],
        )
        .is_ok_and(|found| {
            found.lines().any(|line| match line.split_once(' ') {
                // "key value": the value decides, by git's boolean rules.
                Some((_, value)) => git_boolean(value),
                // A valueless key reads as true in git.
                None => true,
            })
        });
    if !partial {
        return Ok(());
    }
    let version = review::git_identity(root, &["version"])?;
    let supported = version
        .split_whitespace()
        .nth(2)
        .and_then(|v| {
            let mut parts = v.split('.').filter_map(|n| n.parse::<u32>().ok());
            match (parts.next(), parts.next()) {
                (Some(major), Some(minor)) => Some((major, minor)),
                _ => None,
            }
        })
        .is_some_and(|(major, minor)| (major, minor) >= (2, 45));
    if supported {
        Ok(())
    } else {
        Err(format!(
            "this clone is partial and {version:?} is older than 2.45: GIT_NO_LAZY_FETCH is not honored, so the read-only contract cannot be kept; use git 2.45 or newer, or a full clone"
        ))
    }
}

pub(crate) fn review_command(remote: &str, number: u64) -> ExitCode {
    forbid_lazy_fetch();
    let outcome = repo::repository()
        .map_err(|_| "not inside a git repository".to_string())
        .and_then(|repository| enter(repository).map(|()| repository))
        .and_then(|repository| review_pr(repository, remote, number));
    ExitCode::from(outcome.unwrap_or_else(|error| {
        eprintln!("review: no review happened: {error}");
        review::NO_REVIEW
    }))
}

fn review_pr(repository: &repo::Repository, remote: &str, number: u64) -> Result<u8, String> {
    let root = repository.root.as_path();
    if !repo::remote_name(remote) {
        return Err(format!("{remote:?} is not a remote name"));
    }
    let slug = github_slug(root, remote)?;
    let view = pr_view(root, &slug, number)?;
    // W-4: a cross-repository (fork) PR is advisory-only — a read-only
    // token can neither comment nor publish — and fork-ness that cannot be
    // determined counts as fork.
    let fork = view.cross_repository.unwrap_or(true);
    if !fork {
        // Publication pushes to the remote name; a divergent pushurl must
        // be refused before any review work happens (review finding
        // 2026-12-29).
        verify_push_url(root, remote, &slug)?;
    }
    if fork {
        eprintln!(
            "review: PR #{number} is a cross-repository (fork) PR, or its fork-ness could not be determined: advisory only — no verdict comment, no note publication (WP-13 W-4)"
        );
    }
    let fetched = fetch_pr(root, remote, &view)?;
    // The reviewer profiles come from the BASE commit, not the head under
    // review: an untrusted fork head must not shape which executable
    // receives the review prompt on the maintainer's machine (review
    // finding 2026-12-29). The head is still what is reviewed.
    let profiles = base_profiles(root, &view.base_oid)?;
    let harnesses = crate::harness::Harnesses::load(Some(&profiles))?;
    // The review runs with the PR head checked out, as a local review runs
    // with HEAD checked out: a detached worktree of its own, removed after.
    // A fork review is kept under the advisory ref, never the shared one.
    let notes = if fork { ADVISORY_NOTES } else { review::NOTES };
    let worktree =
        std::env::temp_dir().join(format!("sykli-pr-{}-{}", number, crate::private_name()));
    let worktree_text = worktree.to_str().ok_or_else(|| {
        format!(
            "the review worktree path is not UTF-8: {}",
            worktree.display()
        )
    })?;
    git_within(
        root,
        &["worktree", "add", "--detach", worktree_text, &view.head_oid],
        WORKTREE_WAITS,
        "git worktree add",
    )?;
    let reviewed = review_in(&worktree, repository, &fetched.base_ref, &harnesses, notes);
    let cleanup = git_within(
        root,
        &["worktree", "remove", "--force", worktree_text],
        WORKTREE_WAITS,
        "git worktree remove",
    );
    if let Err(error) = cleanup {
        eprintln!(
            "review: could not remove the review worktree {}: {error}",
            worktree.display()
        );
    }
    let _ = std::fs::remove_dir_all(&profiles);
    let Some(record) = reviewed? else {
        return Err(format!(
            "PR #{number} head is already contained in its base: nothing to review"
        ));
    };
    println!("{}", review::summary(&record));
    for finding in &record.findings {
        println!("  [{}] {}", finding.level, finding.text);
    }
    if !fork {
        // W-5: the note is the evidence; publish it to the shared ref so the
        // landing clone can fetch it. A publication that fails is a visible
        // failure and no comment is posted over it. The guarded share
        // refuses to overwrite a remote review of any tree but the one just
        // reviewed (review finding 2026-12-29).
        let kept = hook::share_notes_review(repository, remote, &[review::NOTES], &record.tree)
            .map_err(|error| {
                format!("the review note could not be published to {remote}: {error}")
            })?;
        if !kept.contains(&review::NOTES) {
            return Err(format!(
                "the review note was not among the notes shared to {remote}"
            ));
        }
        eprintln!("review: note published to {remote} (refs/notes/sykli/review)");
        // The note on the head tree must still be THIS review's before any
        // verdict comment is posted over it (see `verify_note_unchanged`):
        // checked once here, after publication, and once more immediately
        // before the comment is posted.
        verify_note_unchanged(root, &record)?;
        // The comment is judged from the record in memory, never from a
        // fresh read of the notes ref (see `judge_record`).
        let status = status_document_with_record(repository, remote, number, &record)?;
        // The PR must still be the head that was reviewed: a head that moved
        // to other content during the review gets no comment over this one.
        if status.head_tree != record.tree {
            return Err(format!(
                "PR #{number} moved during the review (head tree {} now, {} reviewed): no comment posted; re-run",
                status.head_tree, record.tree
            ));
        }
        // Last check before delivery: a concurrent review may have replaced
        // the note while the status above was being resolved.
        verify_note_unchanged(root, &record)?;
        let body = verdict_comment(&status);
        // Fail closed on delivery: a comment that does not parse back to the
        // verdict it claims is not posted.
        parse_comment(&body)
            .map_err(|error| format!("the verdict comment does not parse back: {error}"))?;
        gh(
            root,
            &slug,
            &["pr", "comment", &number.to_string(), "--body", &body],
        )
        .map_err(|error| {
            format!("the verdict comment could not be posted on PR #{number}: {error}")
        })?;
        eprintln!("review: verdict comment posted on PR #{number}");
    } else {
        eprintln!(
            "review: fork PR: verdict comment and note publication skipped (advisory only); the note is kept locally under {ADVISORY_NOTES}"
        );
    }
    Ok(review::exit_code(&record))
}

/// The note on the reviewed tree must still be THIS review's before a
/// verdict comment is posted over it. The write lease and the publication
/// lease are separate, brief holds, so a concurrent review of the same
/// tree can replace the note between them and while the comment is being
/// built; delivering another review's verdict with this run's exit code
/// would be a silent lie (review finding 2026-12-29). The note is read
/// back byte for byte and compared with what this run wrote; anything
/// else fails said, and no comment is posted.
pub(crate) fn verify_note_unchanged(root: &Path, record: &review::Record) -> Result<(), String> {
    match review::read_note(root, review::NOTES, &record.tree) {
        Ok(Some(bytes)) => {
            // Reconstruct what this run wrote — the record plus its pins, as
            // `write_with_pins` encodes them via `note_bytes` — and compare
            // byte for byte. The pins are read from the note itself: a note
            // a concurrent review replaced holds a different record, which
            // this reconstruction (from THIS record) cannot reproduce, so it
            // still fails said; a note whose bytes were re-formatted likewise
            // mismatches the canonical encoding.
            let expected = review::note_bytes(record, &review::pins_of(&bytes)?)?;
            if bytes == expected {
                Ok(())
            } else {
                Err(format!(
                    "the review note on {} was replaced by another review before the verdict comment was posted: no comment posted; re-run",
                    record.tree
                ))
            }
        }
        Ok(None) => Err(format!(
            "the review note on {} is gone before the verdict comment was posted: no comment posted; re-run",
            record.tree
        )),
        Err(error) => Err(format!(
            "the review note on {} cannot be read back before the verdict comment was posted: {error}: no comment posted; re-run",
            record.tree
        )),
    }
}

/// The reviewer profiles of the base commit, materialized in a directory of
/// their own: `.toimija/harnesses` as the base carries it, so the head under
/// review cannot shape reviewer selection. Bounded git reads only.
fn base_profiles(root: &Path, base_oid: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("sykli-pr-profiles-{}", crate::private_name()));
    let listed = review::git(
        root,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            base_oid,
            "--",
            ".toimija/harnesses",
        ],
    )?;
    for name in listed.lines() {
        // git names no `..` component in a tree, so the path stays inside.
        let text = review::git(root, &["show", &format!("{base_oid}:{name}")])?;
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        std::fs::write(&path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    }
    Ok(dir)
}

/// The review itself, run in the detached worktree at the PR head, against
/// the fetched base branch — the same harness, prompt and note as a local
/// review, but always fresh: a CI re-run must produce a fresh note. The
/// profiles and the notes ref are the caller's (base profiles; the advisory
/// ref for a fork).
fn review_in(
    worktree: &Path,
    repository: &repo::Repository,
    base_ref: &str,
    harnesses: &crate::harness::Harnesses,
    notes: &str,
) -> Result<Option<Record>, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let forbidden = review::Forbidden::of(repository);
    let find = || review::installed(&path, &forbidden, harnesses).and_then(review::reviewers);
    review::review_fresh(
        worktree,
        base_ref,
        &find,
        &forbidden,
        &review::run_agent,
        harnesses,
        notes,
    )
}

/// Where a pull request stands, as one `sykli-status-pr.v1` document.
/// Read-only: no fetch, no note written, no comment posted.
pub(crate) struct StatusPr {
    number: u64,
    head: String,
    base: String,
    head_tree: String,
    review_state: &'static str,
    level: Option<Level>,
    // The note's findings by severity; None when no note reads — a missing
    // piece is null, never zero.
    blocking: Option<usize>,
    look: Option<usize>,
    note_tree: Option<String>,
    at: Option<u64>,
    overruled: Option<bool>,
    gate_state: &'static str,
    receipt: Option<String>,
    ci_state: &'static str,
    missing: Vec<&'static str>,
    warnings: Vec<String>,
}

impl StatusPr {
    /// The document, with every field present and `null` where nothing is
    /// recorded — a missing piece is null, never guessed and never zero.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "schema": SCHEMA,
            "pr": self.number,
            "head": self.head,
            "base": self.base,
            "head_tree": self.head_tree,
            "review": {
                "state": self.review_state,
                "level": self.level.map(|level| level.to_string()),
                "findings": match (self.blocking, self.look) {
                    (Some(blocking), Some(look)) => {
                        serde_json::json!({ "blocking": blocking, "look": look })
                    }
                    _ => serde_json::Value::Null,
                },
                "note_tree": self.note_tree,
                "at": self.at,
                "overruled": self.overruled,
            },
            "gate": { "state": self.gate_state, "receipt": self.receipt },
            "ci": { "state": self.ci_state },
            "missing": self.missing,
            "warnings": self.warnings,
        })
    }
}

/// `sykli status --pr N --json [--remote NAME]`: emit the document. Exit 0
/// when it is emitted (work may be unfinished — the `missing` list says
/// what), 2 when the PR cannot be resolved at all.
pub(crate) fn status_command(remote: &str, number: u64) -> ExitCode {
    forbid_lazy_fetch();
    let outcome = repo::repository()
        .map_err(|_| "not inside a git repository".to_string())
        .and_then(|repository| enter(repository).map(|()| repository))
        .and_then(|repository| status_document(repository, remote, number));
    match outcome {
        Ok(status) => {
            println!("{}", status.to_json());
            for warning in &status.warnings {
                eprintln!("warning: {warning}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("status: {error}");
            ExitCode::from(review::NO_REVIEW)
        }
    }
}

/// The review section of a status document: what the note on the head
/// tree says, judged fail-closed. A field no note establishes is None,
/// never a guessed value.
struct ReviewJudgement {
    state: &'static str,
    level: Option<Level>,
    blocking: Option<usize>,
    look: Option<usize>,
    note_tree: Option<String>,
    at: Option<u64>,
    overruled: Option<bool>,
}

/// The `status --pr` review `state` for a note that reads, matches the base,
/// and carries the reviewer evidence, decided by the pre-push hook's own
/// passability check so the status and the hook cannot drift apart. A review
/// the hook refuses reads `unpinned`, never `fresh`; the caller surfaces the
/// refusal as a warning. (A blocking review passes the check and reads `fresh`
/// here — `re-review` catches it by level, as before.)
fn hook_agreeing_state(passable: &Result<(), String>) -> &'static str {
    match passable {
        Ok(()) => "fresh",
        Err(_) => "unpinned",
    }
}

/// Judge a record this run already holds in memory. `review --pr` builds
/// its verdict comment from this, never from a fresh read of the notes
/// ref: the write and publication leases are brief and separate, so a
/// concurrent review of the same tree can replace the note while the
/// comment is being built, and a comment built from a re-read would
/// deliver another review's verdict with this run's exit code (review
/// finding 2026-12-29).
fn judge_record(
    root: &Path,
    record: &review::Record,
    head_tree: &str,
    base_oid: &str,
    forbidden: &review::Forbidden,
    warnings: &mut Vec<String>,
) -> ReviewJudgement {
    // A review answers only for the tip it was read against, and only
    // with its reviewer's evidence, as the pre-push hook judges it.
    let state = if record.tree != head_tree || record.base != base_oid {
        "stale"
    } else if let Some(why) = review::unproven(record, forbidden) {
        warnings.push(format!(
            "the review kept on {head_tree} {why}: the pre-push hook refuses it"
        ));
        "no-evidence"
    } else {
        // Agree with the pre-push hook about a review it refuses: earlier
        // findings unpinned, or the chain unreadable. `ensure_passable` is the
        // hook's own check, so the two cannot drift.
        let passable = review::ensure_passable(root, record, forbidden);
        if let Err(why) = &passable {
            warnings.push(format!(
                "the review kept on {head_tree} {why}: the pre-push hook refuses it"
            ));
        }
        hook_agreeing_state(&passable)
    };
    ReviewJudgement {
        state,
        level: Some(record.level),
        blocking: Some(
            record
                .findings
                .iter()
                .filter(|finding| finding.level == Level::Blocking)
                .count(),
        ),
        look: Some(
            record
                .findings
                .iter()
                .filter(|finding| finding.level == Level::Look)
                .count(),
        ),
        note_tree: Some(record.tree.clone()),
        at: Some(record.at),
        overruled: Some(record.overruled.is_some()),
    }
}

/// Read and judge the note the head tree carries in this clone, for the
/// read-only `status --pr`: a snapshot of what this clone can see. A notes
/// ref this clone has not fetched reads `unknown` — a note may exist on
/// the remote that this clone cannot see.
fn read_judgement(
    root: &Path,
    head_tree: &str,
    base_oid: &str,
    forbidden: &review::Forbidden,
    warnings: &mut Vec<String>,
) -> Result<ReviewJudgement, String> {
    let none = ReviewJudgement {
        state: "unknown",
        level: None,
        blocking: None,
        look: None,
        note_tree: None,
        at: None,
        overruled: None,
    };
    let listed = review::git_identity(
        root,
        &["for-each-ref", "--format=%(refname)", review::NOTES],
    )?;
    if listed.trim().is_empty() {
        warnings.push(format!(
            "{} is not fetched in this clone: a published review cannot be seen here; fetch notes first",
            review::NOTES
        ));
        return Ok(none);
    }
    match review::read_note(root, review::NOTES, head_tree) {
        Err(error) => {
            warnings.push(format!(
                "the review note on {head_tree} cannot be read: {error}"
            ));
            Ok(none)
        }
        Ok(None) => Ok(ReviewJudgement {
            state: "unreviewed",
            ..none
        }),
        Ok(Some(bytes)) => match review::record_of(&bytes, head_tree) {
            Err(error) => {
                warnings.push(error);
                Ok(ReviewJudgement {
                    state: "unreadable",
                    ..none
                })
            }
            Ok(record) => Ok(judge_record(
                root, &record, head_tree, base_oid, forbidden, warnings,
            )),
        },
    }
}

/// Resolve and judge one pull request. Only resolution failures are errors:
/// everything else reads `unknown` with a warning, never a guessed value.
fn status_document(
    repository: &repo::Repository,
    remote: &str,
    number: u64,
) -> Result<StatusPr, String> {
    status_document_by(repository, remote, number, None)
}

/// The status document of the review this run just recorded, judged from
/// the record in memory rather than a fresh read of the notes ref (see
/// `judge_record`).
fn status_document_with_record(
    repository: &repo::Repository,
    remote: &str,
    number: u64,
    record: &review::Record,
) -> Result<StatusPr, String> {
    status_document_by(repository, remote, number, Some(record))
}

fn status_document_by(
    repository: &repo::Repository,
    remote: &str,
    number: u64,
    record: Option<&review::Record>,
) -> Result<StatusPr, String> {
    let root = repository.root.as_path();
    if !repo::remote_name(remote) {
        return Err(format!("{remote:?} is not a remote name"));
    }
    let mut warnings = Vec::new();
    let slug = github_slug(root, remote)?;
    let view = pr_view(root, &slug, number)?;
    let head_tree = head_tree(root, &slug, &view)?;
    let forbidden = review::Forbidden::of(repository);

    let judgement = match record {
        Some(record) => judge_record(
            root,
            record,
            &head_tree,
            &view.base_oid,
            &forbidden,
            &mut warnings,
        ),
        None => read_judgement(root, &head_tree, &view.base_oid, &forbidden, &mut warnings)?,
    };

    // The gate, judged from this clone's kept receipts as `status --commit`
    // judges them, when the head commit is here at all.
    let (gate_state, receipt) = gate(root, &view, &mut warnings);
    // CI, read through one bounded `gh` call.
    let ci_state = ci(root, &slug, &view, &mut warnings);
    // What still blocks landing, fail-closed: what cannot be judged is
    // listed, with a warning saying why.
    let mut missing = Vec::new();
    if owner_word_missing(root, &view, &head_tree, &mut warnings) {
        missing.push("owner-word");
    }
    let re_review = judgement.state != "fresh"
        || (judgement.level == Some(Level::Blocking) && judgement.overruled == Some(false));
    if re_review {
        missing.push("re-review");
    }
    if gate_state != "proven" {
        missing.push("gate");
    }
    if ci_state != "green" {
        missing.push("ci");
    }
    debug_assert!(missing.iter().all(|token| MISSING_ORDER.contains(token)));

    Ok(StatusPr {
        number,
        head: view.head_oid.clone(),
        base: view.base_oid.clone(),
        head_tree,
        review_state: judgement.state,
        level: judgement.level,
        blocking: judgement.blocking,
        look: judgement.look,
        note_tree: judgement.note_tree,
        at: judgement.at,
        overruled: judgement.overruled,
        gate_state,
        receipt,
        ci_state,
        missing,
        warnings,
    })
}

/// The head commit's tree: read git-natively when the commit is in this
/// clone, else through one bounded `gh api` read. Unresolvable both ways is
/// an error — without the tree no note can be looked up.
fn head_tree(root: &Path, slug: &str, view: &PrView) -> Result<String, String> {
    if review::commit_exists(root, &view.head_oid)? {
        return review::git_identity(root, &["rev-parse", &format!("{}^{{tree}}", view.head_oid)]);
    }
    // The endpoint is built from the pinned slug, never from an answer `gh`
    // gave; `gh api` takes no `--repo` (review finding 2026-12-29).
    let raw = gh_api(root, slug, &format!("git/commits/{}", view.head_oid))?;
    let answer: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|error| format!("gh api answered unreadably: {error}"))?;
    let tree = answer["tree"]["sha"].as_str().unwrap_or_default();
    if !object_id(tree) {
        return Err(format!("gh api names no tree for {}: {raw}", view.head_oid));
    }
    Ok(tree.to_string())
}

/// The receipt that decided a `passed` verdict, mirroring the evaluator's
/// selector (`evaluate::select`): the newest RECORDED result when any run in
/// this clone recorded one, else the newest result — a failure on a tie,
/// then the run id. A newer unrecorded pass never outranks the recorded
/// result that decided (review finding 2026-12-29). None when no current
/// entry decides a pass — the gate then claims no receipt, never a guessed
/// one.
fn deciding_receipt(current: &serde_json::Value) -> Option<String> {
    let entries: Vec<&serde_json::Value> = current
        .as_array()?
        .iter()
        .filter(|entry| entry["judgement"].as_str() != Some("partial"))
        .collect();
    let newest = |recorded: bool| {
        entries
            .iter()
            .filter(|entry| (entry["recorded"] == true) == recorded)
            .max_by_key(|entry| {
                (
                    entry["started_at_ms"].as_u64().unwrap_or(0),
                    entry["judgement"] != "verified",
                    entry["run"].as_str().unwrap_or(""),
                )
            })
    };
    let decider = match newest(true) {
        Some(last) if last["judgement"] == "verified" => Some(last),
        Some(_) => None,
        None => newest(false).filter(|last| last["judgement"] == "verified"),
    };
    decider.and_then(|entry| entry["digest"].as_str().map(str::to_string))
}

/// The repository's own contract name, resolved against the repository
/// ROOT, not the caller's working directory: `resolve_contract` checks
/// existence relative to the cwd, so a command invoked from a subdirectory
/// would miss a root `sykli.json` and judge the wrong contract (review
/// finding 2026-12-29). The name is repo-relative, as `git show REV:PATH`
/// and the commit-status machinery expect.
fn contract_name(root: &Path) -> &'static str {
    if !root.join("sykli.rs").exists() && root.join("sykli.json").exists() {
        "sykli.json"
    } else {
        "sykli.rs"
    }
}

/// The gate state for the head commit, judged from this clone's kept
/// receipts as `sykli status --commit` judges them. A head commit this
/// clone does not have cannot be judged: unknown, with a warning.
fn gate(root: &Path, view: &PrView, warnings: &mut Vec<String>) -> (&'static str, Option<String>) {
    match review::commit_exists(root, &view.head_oid) {
        Ok(true) => {}
        Ok(false) => {
            warnings.push(format!(
                "the head commit {} is not in this clone: the gate cannot be judged here; fetch it first",
                view.head_oid
            ));
            return ("unknown", None);
        }
        Err(error) => {
            warnings.push(format!(
                "the head commit {} cannot be read: {error}",
                view.head_oid
            ));
            return ("unknown", None);
        }
    }
    // Absolute, anchored at the repository root: the commit-status
    // machinery resolves a relative contract path against the caller's
    // working directory, which would judge a subdirectory's contract (review
    // finding 2026-12-29).
    let contract = root.join(contract_name(root));
    // Read-only, whatever the environment says: the shadow projectors
    // (v2 document, proof envelopes) are off, so no proof file is
    // published and the document keeps its stable v1 shape (review
    // finding 2026-12-29).
    match crate::status::commit_status_read_only(&view.head_oid, &contract) {
        Ok(document) => {
            let verdict = document["verdict"].as_str().unwrap_or("unknown");
            match verdict {
                "passed" => {
                    // The deciding receipt, as the evaluator's selector
                    // decided the verdict — not merely the newest verified
                    // receipt (review finding 2026-12-29).
                    let receipt = deciding_receipt(&document["current"])
                        .map(|digest| format!("rcpt_{digest}"));
                    ("proven", receipt)
                }
                "unknown" => {
                    warnings.push(format!(
                        "the gate of {} cannot be judged: {}",
                        view.head_oid,
                        document["conflict"]
                            .as_str()
                            .unwrap_or("the commit status reads unknown")
                    ));
                    ("unknown", None)
                }
                _ => ("unproven", None),
            }
        }
        Err(error) => {
            warnings.push(format!(
                "the gate of {} cannot be judged: {error}",
                view.head_oid
            ));
            ("unknown", None)
        }
    }
}

/// The CI checks state of the head commit, from one bounded `gh api` read of
/// its check runs. No runs, an unread answer or a read that fails reads
/// unknown with a warning — never green by default.
fn ci(root: &Path, slug: &str, view: &PrView, warnings: &mut Vec<String>) -> &'static str {
    let raw = match gh_api(
        root,
        slug,
        &format!("commits/{}/check-runs?per_page=100", view.head_oid),
    ) {
        Ok(raw) => raw,
        Err(error) => {
            warnings.push(format!(
                "the CI checks of {} cannot be read: {error}",
                view.head_oid
            ));
            return "unknown";
        }
    };
    let answer: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(answer) => answer,
        Err(error) => {
            warnings.push(format!("the CI checks answer is unreadable: {error}"));
            return "unknown";
        }
    };
    let runs = answer["check_runs"].as_array().cloned().unwrap_or_default();
    // Coverage must be established, not assumed: an absent or malformed
    // total_count reads unknown, never green by default (review finding
    // 2026-12-29).
    let Some(total) = answer["total_count"].as_u64() else {
        warnings.push(format!(
            "the CI checks answer names no usable total_count for {}: the CI state cannot be judged",
            view.head_oid
        ));
        return "unknown";
    };
    if runs.is_empty() {
        warnings.push(format!(
            "no check runs are reported for {}: the CI state cannot be judged",
            view.head_oid
        ));
        return "unknown";
    }
    if total < runs.len() as u64 {
        warnings.push(format!(
            "the CI checks answer reports {total} in total but {} runs for {}: the answer is inconsistent, the CI state cannot be judged",
            runs.len(),
            view.head_oid
        ));
        return "unknown";
    }
    if total > runs.len() as u64 {
        warnings.push(format!(
            "only {} of {total} check runs of {} were read: the CI state cannot be judged",
            runs.len(),
            view.head_oid
        ));
        return "unknown";
    }
    let mut state = "green";
    for run in &runs {
        let status = run["status"].as_str().unwrap_or("");
        let conclusion = run["conclusion"].as_str();
        let name = run["name"].as_str().unwrap_or("?");
        if status != "completed" {
            if state == "green" {
                state = "pending";
            }
            continue;
        }
        match conclusion {
            Some("success" | "neutral" | "skipped") => {}
            Some(other) => {
                warnings.push(format!("check run {name:?} concluded {other:?}"));
                state = "failing";
            }
            None => {
                warnings.push(format!("check run {name:?} completed with no conclusion"));
                if state == "green" {
                    state = "pending";
                }
            }
        }
    }
    state
}

/// Whether the owner's word still blocks landing: the head commit's contract
/// asks a person for the paths this PR changes (or for a workflow change),
/// and no approval note on the head tree answers against this base. What
/// cannot be judged — a commit not in this clone, a contract unreadable —
/// counts as missing, with a warning: fail-closed, never a guessed pass.
fn owner_word_missing(
    root: &Path,
    view: &PrView,
    head_tree: &str,
    warnings: &mut Vec<String>,
) -> bool {
    let unjudgeable = |why: String, warnings: &mut Vec<String>| {
        warnings.push(format!("the owner's word cannot be judged: {why}"));
        true
    };
    for (what, oid) in [("head", &view.head_oid), ("base", &view.base_oid)] {
        match review::commit_exists(root, oid) {
            Ok(true) => {}
            Ok(false) => {
                return unjudgeable(
                    format!("the {what} commit {oid} is not in this clone; fetch it first"),
                    warnings,
                );
            }
            Err(error) => {
                return unjudgeable(
                    format!("the {what} commit {oid} cannot be read: {error}"),
                    warnings,
                );
            }
        }
    }
    let contract_path = PathBuf::from(contract_name(root));
    let Some(path) = contract_path.to_str() else {
        return unjudgeable("the contract path is not UTF-8".to_string(), warnings);
    };
    let land_of = |oid: &str| -> Result<Option<Land>, String> {
        let text = review::git(root, &["show", &format!("{oid}:{path}")])?;
        let contract: Contract = serde_json::from_str(&text)
            .map_err(|error| format!("the contract at {oid}:{path} is unreadable: {error}"))?;
        Ok(contract.land)
    };
    let head_land = match land_of(&view.head_oid) {
        Ok(land) => land,
        Err(error) => return unjudgeable(error, warnings),
    };
    let base_land = land_of(&view.base_oid);
    let base = match &base_land {
        Ok(land) => land::Base::Declared(land.as_ref()),
        Err(_) => land::Base::Unknown,
    };
    let needs = match land::needs(head_land.as_ref(), base, || {
        land::changed(root, &view.base_oid, &view.head_oid)
    }) {
        Ok(needs) => needs,
        Err(error) => return unjudgeable(error, warnings),
    };
    if needs.person.is_none() {
        return false;
    }
    let note = match review::read_note(root, land::NOTES, head_tree) {
        Ok(note) => note,
        Err(error) => {
            return unjudgeable(
                format!("the approval note cannot be read: {error}"),
                warnings,
            );
        }
    };
    match land::kept(note.as_deref(), head_tree, &view.base_oid) {
        land::Kept::Approved(_) => false,
        land::Kept::Unreadable(why) => {
            warnings.push(why);
            true
        }
        _ => true,
    }
}

/// The single verdict comment on a pull request (`sykli-verdict-comment.v1`):
/// one greppable block between exact marker lines, and nothing else. The
/// gate and CI lines are snapshots at the moment the comment was posted;
/// `sykli status --pr N --json` is the live view.
pub(crate) fn verdict_comment(status: &StatusPr) -> String {
    let level = status
        .level
        .map(|level| level.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let freshness = if status.review_state == "fresh" {
        "fresh"
    } else {
        "stale"
    };
    let missing = if status.missing.is_empty() {
        "none".to_string()
    } else {
        status.missing.join(", ")
    };
    format!(
        "<!-- {COMMENT_MARK} -->\n\
         ## sykli review: {level}\n\
         head: {} base: {} ({freshness})\n\
         findings: {} blocking · {} look\n\
         gate: {} · CI: {}\n\
         missing: {missing}\n\
         <!-- /{COMMENT_MARK} -->\n",
        land::short(&status.head),
        land::short(&status.base),
        status.blocking.unwrap_or(0),
        status.look.unwrap_or(0),
        status.gate_state,
        status.ci_state,
    )
}

/// A verdict comment parsed back (`sykli-verdict-comment.v1`): the reference
/// implementation a consumer copies. Exactly one block, exact marker lines,
/// the five lines in order, every token validated — a block that does not
/// parse is not a verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedComment {
    pub(crate) level: String,
    pub(crate) head: String,
    pub(crate) base: String,
    pub(crate) freshness: String,
    pub(crate) blocking: u64,
    pub(crate) look: u64,
    pub(crate) gate: String,
    pub(crate) ci: String,
    pub(crate) missing: Vec<String>,
}

pub(crate) fn parse_comment(body: &str) -> Result<ParsedComment, String> {
    let open = format!("<!-- {COMMENT_MARK} -->");
    let close = format!("<!-- /{COMMENT_MARK} -->");
    let lines: Vec<&str> = body.lines().collect();
    // The body is exactly one block — marker, five lines, marker — and
    // nothing else: no surrounding prose, no second marker anywhere.
    if lines.len() != 7 || lines[0] != open || lines[6] != close {
        return Err("the comment is not exactly one verdict block".to_string());
    }
    if body.matches(&open).count() != 1 || body.matches(&close).count() != 1 {
        return Err("the comment carries a marker more than once".to_string());
    }
    let block = &lines[1..6];
    let level = block[0]
        .strip_prefix("## sykli review: ")
        .ok_or_else(|| format!("line 1 is not a level line: {:?}", block[0]))?;
    if !["fine", "look", "blocking"].contains(&level) {
        return Err(format!("unknown level token {level:?}"));
    }
    let head_base = block[1]
        .strip_prefix("head: ")
        .ok_or_else(|| format!("line 2 is not a head/base line: {:?}", block[1]))?;
    let (head, rest) = head_base
        .split_once(" base: ")
        .ok_or_else(|| format!("line 2 names no base: {:?}", block[1]))?;
    let (base, freshness) = rest
        .split_once(" (")
        .and_then(|(base, rest)| rest.strip_suffix(')').map(|freshness| (base, freshness)))
        .ok_or_else(|| format!("line 2 names no freshness: {:?}", block[1]))?;
    for (what, oid) in [("head", head), ("base", base)] {
        if oid.len() != 12 || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!("the {what} id is not 12 hex digits: {oid:?}"));
        }
    }
    if !["fresh", "stale"].contains(&freshness) {
        return Err(format!("unknown freshness token {freshness:?}"));
    }
    let findings = block[2]
        .strip_prefix("findings: ")
        .ok_or_else(|| format!("line 3 is not a findings line: {:?}", block[2]))?;
    let (blocking, look) = findings
        .split_once(" blocking · ")
        .and_then(|(blocking, rest)| rest.strip_suffix(" look").map(|look| (blocking, look)))
        .ok_or_else(|| format!("line 3 is not `N blocking · M look`: {:?}", block[2]))?;
    let blocking = blocking
        .parse::<u64>()
        .map_err(|_| format!("the blocking count is not a number: {blocking:?}"))?;
    let look = look
        .parse::<u64>()
        .map_err(|_| format!("the look count is not a number: {look:?}"))?;
    let gate_ci = block[3]
        .strip_prefix("gate: ")
        .ok_or_else(|| format!("line 4 is not a gate/CI line: {:?}", block[3]))?;
    let (gate, ci) = gate_ci
        .split_once(" · CI: ")
        .ok_or_else(|| format!("line 4 names no CI state: {:?}", block[3]))?;
    if !["proven", "unproven", "unknown"].contains(&gate) {
        return Err(format!("unknown gate token {gate:?}"));
    }
    if !["green", "failing", "pending", "unknown"].contains(&ci) {
        return Err(format!("unknown CI token {ci:?}"));
    }
    let missing = block[4]
        .strip_prefix("missing: ")
        .ok_or_else(|| format!("line 5 is not a missing line: {:?}", block[4]))?;
    let missing = if missing == "none" {
        Vec::new()
    } else {
        // Canonical order, no duplicates: each token strictly after the last.
        let mut at = None;
        missing
            .split(", ")
            .map(|token| {
                let position = MISSING_ORDER
                    .iter()
                    .position(|known| *known == token)
                    .ok_or_else(|| format!("unknown missing token {token:?}"))?;
                if at.is_some_and(|last| position <= last) {
                    return Err(format!(
                        "missing tokens out of canonical order or repeated: {missing:?}"
                    ));
                }
                at = Some(position);
                Ok(token.to_string())
            })
            .collect::<Result<Vec<_>, String>>()?
    };
    Ok(ParsedComment {
        level: level.to_string(),
        head: head.to_string(),
        base: base.to_string(),
        freshness: freshness.to_string(),
        blocking,
        look,
        gate: gate.to_string(),
        ci: ci.to_string(),
        missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        digest: &str,
        judgement: &str,
        recorded: bool,
        at: u64,
        run: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "digest": digest,
            "judgement": judgement,
            "recorded": recorded,
            "started_at_ms": at,
            "run": run,
        })
    }

    #[test]
    fn the_deciding_receipt_is_the_recorded_result_not_the_newest_pass() {
        // An older recorded pass and a newer unrecorded pass: the selector
        // decided on the recorded one, so the gate names it (review finding
        // 2026-12-29).
        let current = serde_json::json!([
            entry("aa", "verified", true, 100, "run-1"),
            entry("bb", "verified", false, 200, "run-2"),
        ]);
        assert_eq!(deciding_receipt(&current).as_deref(), Some("aa"));
    }

    #[test]
    fn the_deciding_receipt_is_the_newest_result_when_nothing_is_recorded() {
        let current = serde_json::json!([
            entry("aa", "verified", false, 100, "run-1"),
            entry("bb", "verified", false, 200, "run-2"),
        ]);
        assert_eq!(deciding_receipt(&current).as_deref(), Some("bb"));
    }

    #[test]
    fn no_receipt_is_claimed_when_the_newest_recorded_result_failed() {
        let current = serde_json::json!([
            entry("aa", "verified", true, 100, "run-1"),
            entry("bb", "failed", true, 200, "run-2"),
        ]);
        assert_eq!(deciding_receipt(&current), None);
    }

    #[test]
    fn a_partial_entry_never_decides() {
        let current = serde_json::json!([
            entry("aa", "verified", true, 100, "run-1"),
            entry("bb", "partial", true, 200, "run-2"),
        ]);
        assert_eq!(deciding_receipt(&current).as_deref(), Some("aa"));
        assert_eq!(deciding_receipt(&serde_json::json!([])), None);
        assert_eq!(deciding_receipt(&serde_json::Value::Null), None);
    }

    fn status() -> StatusPr {
        StatusPr {
            number: 332,
            head: "0e0ca98f1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f".to_string(),
            base: "9eb4e3f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7".to_string(),
            head_tree: "5fc1504f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d".to_string(),
            review_state: "fresh",
            level: Some(Level::Blocking),
            blocking: Some(2),
            look: Some(1),
            note_tree: Some("5fc1504f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d".to_string()),
            at: Some(1760000000),
            overruled: Some(false),
            gate_state: "unproven",
            receipt: None,
            ci_state: "pending",
            missing: vec!["owner-word", "gate", "ci"],
            warnings: vec![],
        }
    }

    /// Regression (CI review, src/pr.rs:753): `status --pr` read an unpinned
    /// passing review as `fresh` and so recommended no re-review, even though
    /// the pre-push hook refuses the same review. The state now comes from the
    /// hook's own passability check, so the two agree by construction.
    #[test]
    fn a_review_the_hook_refuses_reads_unpinned_not_fresh() {
        // A passing review the hook refuses — an earlier blocking finding
        // neither pinned nor overruled, or the earlier-round chain unreadable —
        // reads `unpinned`, never `fresh`.
        assert_eq!(
            hook_agreeing_state(&Err("an earlier blocking finding is unpinned".to_string())),
            "unpinned"
        );
        assert_eq!(
            hook_agreeing_state(&Err("the earlier-round chain is unreadable".to_string())),
            "unpinned"
        );
        // A review the hook passes reads `fresh`: a clean passing review, or a
        // blocking one (which `re-review` catches by level, separately).
        assert_eq!(hook_agreeing_state(&Ok(())), "fresh");
    }

    #[test]
    fn the_comment_round_trips_through_its_parser() {
        let body = verdict_comment(&status());
        let parsed = parse_comment(&body).unwrap();
        assert_eq!(parsed.level, "blocking");
        assert_eq!(parsed.head, "0e0ca98f1c2d");
        assert_eq!(parsed.base, "9eb4e3f1a2b3");
        assert_eq!(parsed.freshness, "fresh");
        assert_eq!(parsed.blocking, 2);
        assert_eq!(parsed.look, 1);
        assert_eq!(parsed.gate, "unproven");
        assert_eq!(parsed.ci, "pending");
        assert_eq!(parsed.missing, ["owner-word", "gate", "ci"]);
    }

    #[test]
    fn a_comment_with_no_missing_reads_none() {
        let mut status = status();
        status.missing = Vec::new();
        status.level = Some(Level::Fine);
        status.review_state = "fresh";
        let body = verdict_comment(&status);
        assert!(body.contains("missing: none\n"), "{body}");
        assert_eq!(parse_comment(&body).unwrap().missing, Vec::<String>::new());
    }

    #[test]
    fn a_stale_review_comments_stale() {
        let mut status = status();
        status.review_state = "stale";
        let body = verdict_comment(&status);
        assert!(body.contains("(stale)"), "{body}");
        assert_eq!(parse_comment(&body).unwrap().freshness, "stale");
    }

    #[test]
    fn a_block_without_its_markers_is_no_verdict() {
        assert!(parse_comment("## sykli review: fine\n").is_err());
        let body = verdict_comment(&status());
        assert!(
            parse_comment(&body.replace("<!-- sykli-verdict:v1 -->", "<!-- sykli-verdict:v2 -->"))
                .is_err()
        );
    }

    #[test]
    fn two_blocks_are_no_verdict() {
        let body = verdict_comment(&status());
        let twice = format!("{body}{body}");
        assert!(parse_comment(&twice).is_err());
    }

    #[test]
    fn surrounding_prose_is_no_verdict() {
        let body = verdict_comment(&status());
        assert!(parse_comment(&format!("looking at this PR\n{body}")).is_err());
        assert!(parse_comment(&format!("{body}that is all\n")).is_err());
        // A second closing marker anywhere is no verdict either.
        let extra = body.replace(
            "<!-- /sykli-verdict:v1 -->",
            "<!-- /sykli-verdict:v1 -->\n<!-- /sykli-verdict:v1 -->",
        );
        assert!(parse_comment(&extra).is_err());
    }

    #[test]
    fn unordered_or_repeated_missing_tokens_are_no_verdict() {
        let body = verdict_comment(&status());
        let out_of_order = body.replace(
            "missing: owner-word, gate, ci",
            "missing: gate, owner-word, ci",
        );
        assert!(parse_comment(&out_of_order).is_err());
        let repeated = body.replace("missing: owner-word, gate, ci", "missing: gate, gate, ci");
        assert!(parse_comment(&repeated).is_err());
    }

    #[test]
    fn an_unknown_token_is_no_verdict() {
        let body = verdict_comment(&status())
            .replace("## sykli review: blocking", "## sykli review: green");
        assert!(parse_comment(&body).is_err());
        let body = verdict_comment(&status()).replace("gate: unproven", "gate: passed");
        assert!(parse_comment(&body).is_err());
        let body =
            verdict_comment(&status()).replace("missing: owner-word, gate, ci", "missing: maybe");
        assert!(parse_comment(&body).is_err());
    }

    #[test]
    fn a_short_oid_is_twelve_hex_digits() {
        assert_eq!(
            land::short("0e0ca98f1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f"),
            "0e0ca98f1c2d"
        );
    }

    #[test]
    fn an_object_id_is_40_or_64_hex_digits() {
        assert!(object_id("0e0ca98f1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f"));
        assert!(!object_id("0e0ca98"));
        assert!(!object_id("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"));
    }

    #[test]
    fn the_document_carries_every_field_with_nulls_where_nothing_is_recorded() {
        let mut status = status();
        status.review_state = "unreviewed";
        status.level = None;
        status.blocking = None;
        status.look = None;
        status.note_tree = None;
        status.at = None;
        status.overruled = None;
        let document = status.to_json();
        assert_eq!(document["schema"], "sykli-status-pr.v1");
        assert_eq!(document["pr"], 332);
        assert!(document["review"]["level"].is_null());
        assert!(document["review"]["findings"].is_null());
        assert!(document["review"]["note_tree"].is_null());
        assert!(document["review"]["at"].is_null());
        assert!(document["review"]["overruled"].is_null());
        assert_eq!(document["review"]["state"], "unreviewed");
        assert!(document["gate"]["receipt"].is_null());
        assert_eq!(
            document["missing"],
            serde_json::json!(["owner-word", "gate", "ci"])
        );
        assert!(document["warnings"].is_array());
    }
}
