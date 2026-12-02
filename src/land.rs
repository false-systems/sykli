//! `land`: what a push to the default branch needs besides its proof, as the
//! contract declares it (`sykli::Land`), and the person's word some changes
//! wait for (`sykli approve`).
//!
//! A `land.person` pattern is a path from the repository's root, its
//! segments separated by `/`. `*` matches any characters within one segment
//! (a leading dot too), `**` as a whole segment matches any number of
//! segments (none too), and every other character matches itself, case
//! included. A pattern covers a path it matches and everything under one:
//! `.github` covers `.github/workflows/ci.yml`, as `.github/**` does. Nothing
//! else is special, and what other glob dialects give meaning to (`?`, `[`,
//! `]`, `{`, `}`, `\`, a leading `!`) is refused rather than taken literally,
//! as are an empty pattern, a leading or trailing `/`, an empty, `.` or `..`
//! segment, and `**` inside a segment.

#[cfg(unix)]
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::path::Path;
use sykli::{Land, Review};

/// One `land.person` pattern, read by `pattern`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pattern {
    segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    /// `**`: any number of whole segments.
    Any,
    /// A segment where `*` matches any characters but `/`.
    Glob(String),
}

/// Characters other glob dialects give a meaning this one does not have.
const NOT_SPECIAL: [char; 6] = ['?', '[', ']', '{', '}', '\\'];

/// The pattern `text` writes, or why it is not one.
pub(crate) fn pattern(text: &str) -> Result<Pattern, String> {
    if text.is_empty() {
        return Err("is empty".into());
    }
    if text.starts_with('/') {
        return Err("has a leading /: write it as a path from the repository's root".into());
    }
    if text.ends_with('/') {
        return Err(
            "has a trailing /: name the directory without it; a pattern covers everything \
             under what it matches"
                .into(),
        );
    }
    if text.starts_with('!') {
        return Err("starts with !, and there is no negation".into());
    }
    if let Some(special) = text.chars().find(|c| NOT_SPECIAL.contains(c)) {
        return Err(format!(
            "uses `{special}`, which means nothing here: only `*` and `**` are special"
        ));
    }
    let mut segments = Vec::new();
    for segment in text.split('/') {
        match segment {
            "" => return Err("has an empty segment (//)".into()),
            "." | ".." => return Err("has a `.` or `..` segment".into()),
            "**" => {
                // `**/**` matches what `**` does.
                if segments.last() != Some(&Segment::Any) {
                    segments.push(Segment::Any);
                }
            }
            _ if segment.contains("**") => {
                return Err("uses ** inside a segment: it stands alone between slashes".into());
            }
            _ => segments.push(Segment::Glob(segment.to_string())),
        }
    }
    Ok(Pattern { segments })
}

impl Pattern {
    /// Whether `path` (from the repository's root, `/`-separated) is one the
    /// pattern matches, or is under one: whether the pattern matches some
    /// leading run of the path's parts. Worked out one segment at a time
    /// against every part at once, so each glob is tried on each part at
    /// most once, however many `**` the pattern has.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn covers(&self, path: &str) -> bool {
        let parts = path.split('/').collect::<Vec<_>>();
        // `reached[j]`: the segments read so far match the first `j` parts.
        let mut reached = vec![false; parts.len() + 1];
        reached[0] = true;
        for segment in &self.segments {
            match segment {
                // Any number of whole parts: every place from one reached on.
                Segment::Any => {
                    let mut any = false;
                    for at in &mut reached {
                        any |= *at;
                        *at = any;
                    }
                }
                // One part the glob matches, after a place reached. Last
                // place first, so `reached[j - 1]` is still the one before.
                Segment::Glob(glob) => {
                    for j in (1..reached.len()).rev() {
                        reached[j] =
                            reached[j - 1] && wildcard(glob.as_bytes(), parts[j - 1].as_bytes());
                    }
                    reached[0] = false;
                }
            }
        }
        // Matching no part covers nothing.
        reached[1..].contains(&true)
    }
}

#[cfg(test)]
thread_local! {
    /// How many times `wildcard` ran on this thread, for the test that
    /// bounds what matching a path costs.
    static WILDCARDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `text` (one segment) matches `glob`, where `*` matches any run of
/// bytes and every other byte itself.
#[cfg_attr(not(unix), allow(dead_code))]
fn wildcard(glob: &[u8], text: &[u8]) -> bool {
    #[cfg(test)]
    WILDCARDS.with(|ran| ran.set(ran.get() + 1));
    let (mut g, mut t) = (0, 0);
    // The last `*` seen, and where in `text` it is matched up to.
    let mut star = None;
    while t < text.len() {
        if glob.get(g) == Some(&b'*') {
            star = Some((g, t));
            g += 1;
        } else if glob.get(g) == Some(&text[t]) {
            g += 1;
            t += 1;
        } else if let Some((at, upto)) = star {
            g = at + 1;
            t = upto + 1;
            star = Some((at, upto + 1));
        } else {
            return false;
        }
    }
    glob[g..].iter().all(|byte| *byte == b'*')
}

/// Every `land.person` pattern of `land` reads, or the first that does not,
/// named.
pub(crate) fn validate(land: &Land) -> Result<(), String> {
    for text in &land.person {
        pattern(text).map_err(|error| format!("land.person pattern {text:?} {error}"))?;
    }
    Ok(())
}

/// Why a push waits for a person: the changed paths a `land.person` pattern
/// covers, and whether it changes the landing workflow itself.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waits {
    pub(crate) paths: Vec<String>,
    pub(crate) workflow: bool,
}

/// What a push to a gated branch needs besides its proof, in the order the
/// hook asks for it: a review, then a person's approval.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Needs {
    pub(crate) review: bool,
    pub(crate) person: Option<Waits>,
}

/// The landing workflow of the tip a push replaces, as the push is judged
/// against it.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub(crate) enum Base<'a> {
    /// The same contract judges both, as one kept outside the repository does.
    Same,
    /// The tip's own contract's `land`: None where it has no `land`, or no
    /// contract.
    Declared(Option<&'a Land>),
    /// The tip's contract cannot be read: taken as a change of workflow.
    Unknown,
}

/// What a push still needs, decided before any note is read. `land` is the
/// pushed commit's, `base` the tip's, and `changed` lists the paths the push
/// changes; it is asked only when some pattern could cover one.
///
/// A review is asked unless both the pushed commit and the tip turn it off.
/// A person is asked when a changed path is covered by a pattern of either,
/// or when the push changes the workflow itself (any difference in what
/// `land` means, an unreadable tip included), so a push cannot take a rule
/// off on its own say.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn needs(
    land: Option<&Land>,
    base: Base<'_>,
    changed: impl FnOnce() -> Result<Vec<String>, String>,
) -> Result<Needs, String> {
    let pushed = land.cloned().unwrap_or_default();
    let (before, workflow) = match base {
        Base::Same => (Some(pushed.clone()), false),
        Base::Declared(declared) => {
            let declared = declared.cloned().unwrap_or_default();
            let changed = declared != pushed;
            (Some(declared), changed)
        }
        Base::Unknown => (None, true),
    };
    let review = pushed.review == Review::Required
        || before
            .as_ref()
            .is_none_or(|before| before.review == Review::Required);
    let patterns = pushed
        .person
        .iter()
        .chain(before.iter().flat_map(|before| before.person.iter()))
        .map(|text| pattern(text).map_err(|error| format!("land.person pattern {text:?} {error}")))
        .collect::<Result<Vec<_>, _>>()?;
    let paths = if patterns.is_empty() {
        Vec::new()
    } else {
        changed()?
            .into_iter()
            .filter(|path| patterns.iter().any(|pattern| pattern.covers(path)))
            .collect()
    };
    let person = (workflow || !paths.is_empty()).then_some(Waits { paths, workflow });
    Ok(Needs { review, person })
}

/// `sykli plan --land`: the landing workflow `contract` declares, alone;
/// with `json`, one `sykli-land.v1` document. Exit 0, or 2 when the
/// contract cannot be read.
pub(crate) fn show(contract: &std::path::Path, json: bool) -> std::process::ExitCode {
    let (loaded, _, _) = match crate::load(contract) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("invalid {}: {error}", contract.display());
            return std::process::ExitCode::from(2);
        }
    };
    let declared = loaded.land.is_some();
    let land = loaded.land.unwrap_or_default();
    if json {
        println!(
            "{}",
            serde_json::json!({
                "schema": "sykli-land.v1",
                "contract": contract.display().to_string(),
                "declared": declared,
                "review": land.review,
                "person": land.person,
            })
        );
        return std::process::ExitCode::SUCCESS;
    }
    print!(
        "{}",
        describe(&contract.display().to_string(), declared, &land)
    );
    std::process::ExitCode::SUCCESS
}

/// The landing workflow for a person, one step a line.
fn describe(contract: &str, declared: bool, land: &Land) -> String {
    let mut text = if declared {
        format!("{contract} lands on the default branch with:\n")
    } else {
        format!("{contract} declares no land, so a push to the default branch needs:\n")
    };
    text.push_str("  1. proof: a passing receipt of the pushed commit's tree (sykli run)\n");
    text.push_str(match land.review {
        Review::Required => {
            "  2. a review of its tree against the tip the push replaces, not blocking \
             (sykli review)\n"
        }
        Review::Off => "  2. no review (land.review is off)\n",
    });
    if land.person.is_empty() {
        text.push_str(
            "  3. a person's approval (sykli approve) only when a change changes what land means\n",
        );
    } else {
        text.push_str(
            "  3. a person's approval of its tree against that tip (sykli approve) when the \
             change touches\n",
        );
        for pattern in &land.person {
            text.push_str(&format!("       {pattern}\n"));
        }
        text.push_str("     or changes what land means\n");
    }
    text
}

/// Where a branch stands against the base, as `status` judges it from how
/// far ahead and behind it is: the hook judges what a push needs only for
/// commits the base lacks (`Judged`), refuses one behind the base until it
/// is merged in, and `status` claims nothing where git cannot count.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    /// Nothing the base lacks.
    Nothing,
    Judged,
    Behind,
    Unknown,
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn standing(ahead: Option<u64>, behind: Option<u64>) -> Standing {
    match (ahead, behind) {
        (Some(0), _) => Standing::Nothing,
        (Some(_), Some(0)) => Standing::Judged,
        (Some(_), Some(_)) => Standing::Behind,
        _ => Standing::Unknown,
    }
}

/// Where a person's approvals are kept: one note per tree, beside reviews
/// and receipts, and shared by the pre-push hook the same way.
#[cfg(unix)]
pub(crate) const NOTES: &str = "refs/notes/sykli/approval";
#[cfg(unix)]
const SCHEMA: &str = "sykli-approval.v1";

/// `sykli-approval.v1`: a person's word that one tree may land on one base.
/// `by` is who git names as the user where it was given (`Name <email>`):
/// a record, not proof of a person.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Approval {
    pub(crate) schema: String,
    pub(crate) tree: String,
    pub(crate) head: String,
    pub(crate) base: String,
    pub(crate) why: String,
    pub(crate) by: String,
    pub(crate) at: u64,
}

/// What the note kept for a tree says to a push onto `tip`.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kept {
    /// No note.
    None,
    /// Approved against exactly the tip.
    Approved(Approval),
    /// Approved, against another base: the same tree on another base is
    /// another change.
    Elsewhere(Approval),
    /// A note that is not an approval of this tree, and why.
    Unreadable(String),
}

/// Judge the approval note kept for `tree` (its bytes, if any) for a push
/// that replaces `tip`.
#[cfg(unix)]
pub(crate) fn kept(note: Option<&[u8]>, tree: &str, tip: &str) -> Kept {
    let Some(bytes) = note else {
        return Kept::None;
    };
    let approval: Approval = match serde_json::from_slice(bytes) {
        Ok(approval) => approval,
        Err(error) => {
            return Kept::Unreadable(format!(
                "the note on {tree} in {NOTES} is not an approval: {error}"
            ));
        }
    };
    if approval.schema != SCHEMA {
        return Kept::Unreadable(format!(
            "the approval of {tree} has schema `{}`, not {SCHEMA}",
            approval.schema
        ));
    }
    let object_id =
        |id: &str| matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    for (field, id) in [
        ("tree", &approval.tree),
        ("head", &approval.head),
        ("base", &approval.base),
    ] {
        if !object_id(id) {
            return Kept::Unreadable(format!(
                "the approval of {tree} names a {field} that is no object id: {id:?}"
            ));
        }
    }
    if approval.tree != tree {
        return Kept::Unreadable(format!(
            "the approval kept on {tree} is of another tree, {}",
            approval.tree
        ));
    }
    if approval.why.trim().is_empty() {
        return Kept::Unreadable(format!("the approval of {tree} gives no reason"));
    }
    if approval.by.trim().is_empty() {
        return Kept::Unreadable(format!("the approval of {tree} was given by no one"));
    }
    if approval.base != tip {
        return Kept::Elsewhere(approval);
    }
    Kept::Approved(approval)
}

/// `sykli approve WHY [--remote NAME] [--branch NAME]`: a person's word
/// that the commit checked out may land on the remote's default branch, as
/// it stands now. Exit 0 when recorded, 2 when nothing was.
#[cfg(unix)]
pub(crate) fn command(remote: &str, branch: Option<&str>, why: &str) -> std::process::ExitCode {
    use crate::{repo, review};
    use std::io::IsTerminal;
    let outcome = repo::repository()
        .map_err(|_| "not inside a git repository".to_string())
        .and_then(|repository| {
            if why.trim().is_empty() {
                return Err("approve takes the reason, in words".to_string());
            }
            review::person_at_terminal_to(
                "approves a change",
                &|name| std::env::var_os(name).is_some(),
                review::processes_above(std::process::id())
                    .and_then(|processes| review::agent_among(&processes, std::process::id())),
                std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
            )?;
            let root = repository.root.as_path();
            let branch = review::default_branch(root, remote, branch)?;
            let approval = approve(root, &format!("refs/remotes/{remote}/{branch}"), why)?;
            println!(
                "approved: tree {} (commit {}) against {remote}/{branch} ({}) by {}: {}",
                short(&approval.tree),
                short(&approval.head),
                short(&approval.base),
                approval.by,
                approval.why
            );
            eprintln!(
                "approve: next: git push {remote} HEAD:{branch} (an approval never replaces the \
                 proof or a review the contract asks for)"
            );
            Ok(())
        });
    match outcome {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("approve: nothing was recorded: {error}");
            std::process::ExitCode::from(2)
        }
    }
}

/// The paths that differ between the trees of commits `from` and `to`, as
/// one `git diff-tree` lists them: added, changed and removed alike (a
/// rename is both its paths), from the repository's root.
#[cfg(unix)]
pub(crate) fn changed(root: &Path, from: &str, to: &str) -> Result<Vec<String>, String> {
    let output = crate::repo::git_command()
        .current_dir(root)
        .args([
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            "--ignore-submodules=none",
            from,
            to,
        ])
        .output()
        .map_err(|error| format!("could not start git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git diff-tree {from} {to}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect())
}

/// The paths each of `commits` changes from `base`, in one `git diff-tree
/// --stdin` however many there are (a line `COMMIT BASE` each): a commit
/// that changes nothing has none.
#[cfg(unix)]
pub(crate) fn changed_from(
    root: &Path,
    base: &str,
    commits: &[String],
) -> Result<std::collections::HashMap<String, Vec<String>>, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = crate::repo::git_command()
        .current_dir(root)
        .args([
            "diff-tree",
            "--stdin",
            "-r",
            "-z",
            "--name-status",
            "--no-renames",
            "--ignore-submodules=none",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start git: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("git's stdin is piped")?;
    let lines = commits
        .iter()
        .map(|commit| format!("{commit} {base}\n"))
        .collect::<String>();
    // Written beside the read: git answers each line as it reads it.
    let writer = std::thread::spawn(move || stdin.write_all(lines.as_bytes()));
    let output = child
        .wait_with_output()
        .map_err(|error| format!("git diff-tree: {error}"))?;
    let written = writer.join().map_err(|_| "writing to git panicked")?;
    if !output.status.success() {
        return Err(format!(
            "git diff-tree: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    written.map_err(|error| format!("git diff-tree: {error}"))?;
    read_changed(&output.stdout, commits)
}

/// What `git diff-tree --stdin -z --name-status` printed for `commits`, in
/// the order they were asked: each commit that changes anything, then a
/// status and a path for each path it changes. A commit that changes
/// nothing prints nothing. A path always follows its status, so a path
/// named like a commit is still a path; anything else is an error, never
/// "nothing changed".
#[cfg_attr(not(unix), allow(dead_code))]
fn read_changed(
    output: &[u8],
    commits: &[String],
) -> Result<std::collections::HashMap<String, Vec<String>>, String> {
    let mut found = commits
        .iter()
        .map(|commit| (commit.clone(), Vec::new()))
        .collect::<std::collections::HashMap<_, _>>();
    let mut tokens = output
        .split(|byte| *byte == 0)
        .filter(|token| !token.is_empty())
        .map(String::from_utf8_lossy);
    let (mut next, mut current) = (0, None);
    while let Some(token) = tokens.next() {
        let status = token.len() == 1 && token.bytes().all(|byte| byte.is_ascii_uppercase());
        if status {
            let path = tokens
                .next()
                .ok_or_else(|| format!("git diff-tree gave status {token} and no path"))?;
            let paths = current
                .as_ref()
                .and_then(|commit| found.get_mut(commit))
                .ok_or_else(|| format!("git diff-tree listed {path} before any commit"))?;
            paths.push(path.into_owned());
            continue;
        }
        let at = commits[next..]
            .iter()
            .position(|commit| *commit == token)
            .ok_or_else(|| format!("git diff-tree printed {token:?} where a commit was due"))?;
        current = Some(commits[next + at].clone());
        next += at + 1;
    }
    Ok(found)
}

/// The first twelve characters of an object id, for messages.
#[cfg(unix)]
pub(crate) fn short(id: &str) -> &str {
    id.char_indices().nth(12).map_or(id, |(at, _)| &id[..at])
}

/// Record a person's approval of the commit checked out at `root`, against
/// its merge base with `base_ref`. The caller has made the person check.
#[cfg(unix)]
pub(crate) fn approve(root: &Path, base_ref: &str, why: &str) -> Result<Approval, String> {
    use crate::review::{git, uncommitted};
    if uncommitted(root)? {
        return Err(
            "uncommitted or untracked files here: an approval is of a commit, so commit first"
                .into(),
        );
    }
    // HEAD is resolved once: the tree and the base are that commit's.
    let head = git(root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    approve_commit(root, &head, base_ref, why)
}

/// `approve` for the commit `head`, as resolved.
#[cfg(unix)]
fn approve_commit(root: &Path, head: &str, base_ref: &str, why: &str) -> Result<Approval, String> {
    use crate::review::{git, now, write_note};
    let name = git(root, &["config", "user.name"])
        .ok()
        .filter(|name| !name.trim().is_empty())
        .ok_or(
            "an approval records who gave it, and git names no user here: set user.name \
             (git config user.name), then approve",
        )?;
    let by = match git(root, &["config", "user.email"]) {
        Ok(email) if !email.trim().is_empty() => format!("{name} <{email}>"),
        _ => name,
    };
    let tree = git(
        root,
        &["rev-parse", "--verify", &format!("{head}^{{tree}}")],
    )?;
    let base = git(root, &["merge-base", base_ref, head])
        .map_err(|error| format!("no common ancestor with {base_ref} ({error}): fetch it first"))?;
    let head = head.to_string();
    if base == head {
        return Err(format!(
            "nothing to approve: this commit is already in {base_ref}"
        ));
    }
    let approval = Approval {
        schema: SCHEMA.to_string(),
        tree,
        head,
        base,
        why: why.to_string(),
        by,
        at: now(),
    };
    let text = serde_json::to_string_pretty(&approval).map_err(|error| error.to_string())? + "\n";
    write_note(root, NOTES, &approval.tree, text.as_bytes())?;
    Ok(approval)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_covers_what_it_matches_and_everything_under_it() {
        for (text, path, covered) in [
            ("AGENTS.md", "AGENTS.md", true),
            ("AGENTS.md", "docs/AGENTS.md", false),
            ("AGENTS.md", "AGENTS.md.bak", false),
            ("AGENTS.md", "agents.md", false),
            (".github", ".github/workflows/ci.yml", true),
            (".github", ".githubx", false),
            (".github/**", ".github/workflows/ci.yml", true),
            (".github/**", ".github", true),
            (".github/**", ".githubx/a.yml", false),
            ("src/*.rs", "src/hook.rs", true),
            ("src/*.rs", "src/.hidden.rs", true),
            ("src/*.rs", "src/a/b.rs", false),
            ("src/*.rs", "src/hook.rsx", false),
            ("src/*.rs", "hook.rs", false),
            ("src/review*", "src/review.rs", true),
            ("src/review*", "src/reviews/x.rs", true),
            ("src/review*", "src/hook.rs", false),
            ("**/AGENTS.md", "AGENTS.md", true),
            ("**/AGENTS.md", "a/b/AGENTS.md", true),
            ("**/AGENTS.md", "a/b/AGENTS.mdx", false),
            ("docs/**/*.md", "docs/a.md", true),
            ("docs/**/*.md", "docs/x/y/a.md", true),
            ("docs/**/*.md", "docs/x/y/a.txt", false),
            ("docs/**/*.md", "other/a.md", false),
            ("src/**/mod.rs", "src/mod.rs", true),
            ("a*b*c", "aXbYc", true),
            ("a*b*c", "abc", true),
            ("a*b*c", "aXcYb", false),
            ("*", "anything/at/all", true),
            ("**", "anything/at/all", true),
            ("*.md", "README.md", true),
            ("*.md", "docs/README.md", false),
            ("dir with space/f", "dir with space/f", true),
        ] {
            let pattern = pattern(text).unwrap_or_else(|error| panic!("{text}: {error}"));
            assert_eq!(pattern.covers(path), covered, "{text:?} covers {path:?}");
        }
    }

    /// A pattern with many `**` is matched against a deep path segment by
    /// segment: each of its globs is tried on each of the path's parts at
    /// most once, never once for every way the `**` could split the path,
    /// which took 19 s for an 81-part path in `sykli status`.
    #[test]
    fn many_double_stars_cost_at_most_globs_times_parts() {
        let pattern = pattern("**/a/**/a/**/a/**/a/**/a/**/b").unwrap();
        let globs = pattern
            .segments
            .iter()
            .filter(|segment| matches!(segment, Segment::Glob(_)))
            .count();
        for (path, covered) in [
            (format!("{}/c", ["a"; 24].join("/")), false),
            (format!("{}/b/c", ["a"; 24].join("/")), true),
        ] {
            let parts = path.split('/').count();
            WILDCARDS.with(|ran| ran.set(0));
            assert_eq!(pattern.covers(&path), covered, "{path}");
            let tried = WILDCARDS.with(std::cell::Cell::get);
            assert!(
                tried <= globs * parts,
                "{path}: {tried} segment matches, more than {globs} globs times {parts} parts"
            );
        }
    }

    /// The rule read the plain way, as `covers` once did: try every leading
    /// run of the path, and every number of parts for each `**`. Right, and
    /// exponential in the number of `**`.
    fn covers_plainly(pattern: &Pattern, path: &str) -> bool {
        fn matches(pattern: &[Segment], path: &[&str]) -> bool {
            match pattern.split_first() {
                None => path.is_empty(),
                Some((Segment::Any, rest)) => {
                    (0..=path.len()).any(|skip| matches(rest, &path[skip..]))
                }
                Some((Segment::Glob(glob), rest)) => {
                    path.split_first().is_some_and(|(first, tail)| {
                        wildcard(glob.as_bytes(), first.as_bytes()) && matches(rest, tail)
                    })
                }
            }
        }
        let parts = path.split('/').collect::<Vec<_>>();
        (1..=parts.len()).any(|leading| matches(&pattern.segments, &parts[..leading]))
    }

    /// Every pattern of up to four segments, against every path of up to
    /// four parts, over a small alphabet, gets the answer the plain reading
    /// gives.
    #[test]
    fn covers_answers_as_the_plain_reading_does() {
        fn every(of: &[&str], most: usize) -> Vec<String> {
            let mut all = of.iter().map(|one| one.to_string()).collect::<Vec<_>>();
            let mut last = all.clone();
            for _ in 1..most {
                last = last
                    .iter()
                    .flat_map(|before| of.iter().map(move |one| format!("{before}/{one}")))
                    .collect();
                all.extend(last.iter().cloned());
            }
            all
        }
        // An empty part too, which no pattern has but a path could.
        let paths = every(&["a", "b", "ab", ""], 4);
        let mut compared = 0;
        for text in every(&["**", "*", "a", "a*", "*b", "b"], 4) {
            let pattern = pattern(&text).unwrap_or_else(|error| panic!("{text}: {error}"));
            for path in &paths {
                assert_eq!(
                    pattern.covers(path),
                    covers_plainly(&pattern, path),
                    "{text:?} covers {path:?}"
                );
                compared += 1;
            }
        }
        assert_eq!(compared, 1554 * 340);
    }

    #[test]
    fn a_pattern_it_cannot_read_is_refused_with_why() {
        for (text, said) in [
            ("", "empty"),
            ("/AGENTS.md", "leading /"),
            ("docs/", "trailing /"),
            ("a//b", "empty segment"),
            ("./a", "`.` or `..`"),
            ("a/../b", "`.` or `..`"),
            ("..", "`.` or `..`"),
            ("a**", "inside a segment"),
            ("**b", "inside a segment"),
            ("a/***/b", "inside a segment"),
            ("src/?.rs", "`?`"),
            ("src/[ab].rs", "`[`"),
            ("src/{a,b}.rs", "`{`"),
            ("a\\b", "`\\`"),
            ("!AGENTS.md", "negation"),
        ] {
            let error = pattern(text)
                .err()
                .unwrap_or_else(|| panic!("{text:?} was read"));
            assert!(error.contains(said), "{text:?}: {error}");
        }
        let land = Land {
            review: Review::Required,
            person: vec!["AGENTS.md".into(), "docs/".into()],
        };
        let error = validate(&land).unwrap_err();
        assert!(error.contains("land.person pattern \"docs/\""), "{error}");
    }

    fn land(review: Review, person: &[&str]) -> Land {
        Land {
            review,
            person: person.iter().map(|text| text.to_string()).collect(),
        }
    }

    fn changed(paths: &[&str]) -> impl FnOnce() -> Result<Vec<String>, String> {
        let paths = paths.iter().map(|path| path.to_string()).collect();
        move || Ok(paths)
    }

    fn waits(paths: &[&str], workflow: bool) -> Option<Waits> {
        Some(Waits {
            paths: paths.iter().map(|path| path.to_string()).collect(),
            workflow,
        })
    }

    #[test]
    fn what_a_push_still_needs() {
        let person = land(Review::Required, &["AGENTS.md", ".github/**"]);
        let off = land(Review::Off, &[]);
        let off_person = land(Review::Off, &["AGENTS.md"]);
        let required = land(Review::Required, &[]);
        let review = |person| Needs {
            review: true,
            person,
        };
        for (label, pushed, base, paths, expected) in [
            // No `land` anywhere: a review, and never a person.
            (
                "no land",
                None,
                Base::Declared(None),
                &["AGENTS.md"][..],
                review(None),
            ),
            (
                "a person path touched",
                Some(&person),
                Base::Declared(Some(&person)),
                &["src/a.rs", "AGENTS.md", ".github/workflows/ci.yml"][..],
                review(waits(&["AGENTS.md", ".github/workflows/ci.yml"], false)),
            ),
            (
                "no person path touched",
                Some(&person),
                Base::Declared(Some(&person)),
                &["src/a.rs"][..],
                review(None),
            ),
            (
                "review off on both sides",
                Some(&off),
                Base::Declared(Some(&off)),
                &["AGENTS.md"][..],
                Needs {
                    review: false,
                    person: None,
                },
            ),
            (
                "review off, a person path touched",
                Some(&off_person),
                Base::Declared(Some(&off_person)),
                &["AGENTS.md"][..],
                Needs {
                    review: false,
                    person: waits(&["AGENTS.md"], false),
                },
            ),
            (
                "the push turns the review off",
                Some(&off),
                Base::Declared(Some(&required)),
                &["sykli.json"][..],
                review(waits(&[], true)),
            ),
            (
                "the push adds land with the review off",
                Some(&off),
                Base::Declared(None),
                &["sykli.json"][..],
                review(waits(&[], true)),
            ),
            (
                "the push drops a person path it changes",
                Some(&required),
                Base::Declared(Some(&person)),
                &["AGENTS.md"][..],
                review(waits(&["AGENTS.md"], true)),
            ),
            (
                "an unreadable tip",
                Some(&off),
                Base::Unknown,
                &[][..],
                review(waits(&[], true)),
            ),
            (
                "one contract judges both",
                Some(&off_person),
                Base::Same,
                &["src/a.rs"][..],
                Needs {
                    review: false,
                    person: None,
                },
            ),
            (
                "an empty land means no land",
                Some(&required),
                Base::Declared(None),
                &["AGENTS.md"][..],
                review(None),
            ),
        ] {
            assert_eq!(
                needs(pushed, base, changed(paths)).unwrap(),
                expected,
                "{label}"
            );
        }
    }

    #[test]
    fn each_commits_paths_are_read_from_one_listing() {
        let [a, b, c] = ["a".repeat(40), "b".repeat(40), "c".repeat(40)];
        let commits = [a.clone(), b.clone(), c.clone()];
        // `b` changes nothing, so it prints nothing.
        let output = format!("{a}\0M\0AGENTS.md\0D\0src/x.rs\0{c}\0A\0{b}x.rs\0");
        let found = read_changed(output.as_bytes(), &commits).unwrap();
        assert_eq!(found[&a], ["AGENTS.md", "src/x.rs"]);
        assert!(found[&b].is_empty());
        assert_eq!(found[&c], [format!("{b}x.rs")]);
        assert!(read_changed(b"", std::slice::from_ref(&a)).unwrap()[&a].is_empty());
        // A path named like a later commit is a path: it follows its status.
        let output = format!("{a}\0A\0{c}\0{c}\0M\0AGENTS.md\0");
        let found = read_changed(output.as_bytes(), &commits).unwrap();
        assert_eq!(found[&a], std::slice::from_ref(&c));
        assert_eq!(found[&c], ["AGENTS.md"]);
        // Anything else is not read as nothing changed.
        for output in [
            format!("{a}\0M\0"),
            format!("{b}\0{a}\0M\0x\0"),
            "M\0x\0".to_string(),
            format!("{a}\0AGENTS.md\0"),
        ] {
            assert!(
                read_changed(output.as_bytes(), &commits).is_err(),
                "{output:?} was read"
            );
        }
    }

    /// `status` judges what a branch needs only where the hook would: with
    /// commits the base lacks and none of the base's missing. Where git
    /// cannot count them, it claims nothing.
    #[test]
    fn status_judges_a_branch_only_where_the_hook_would() {
        for (ahead, behind, expected) in [
            (Some(0), Some(0), Standing::Nothing),
            (Some(0), Some(3), Standing::Nothing),
            (Some(2), Some(0), Standing::Judged),
            (Some(2), Some(1), Standing::Behind),
            (None, None, Standing::Unknown),
            (Some(2), None, Standing::Unknown),
            (None, Some(0), Standing::Unknown),
        ] {
            assert_eq!(standing(ahead, behind), expected, "{ahead:?} {behind:?}");
        }
    }

    #[test]
    fn the_change_is_read_only_when_a_pattern_could_cover_it_and_its_error_is_kept() {
        let none = land(Review::Required, &[]);
        let unread = || -> Result<Vec<String>, String> { panic!("the change was read") };
        assert_eq!(
            needs(Some(&none), Base::Declared(None), unread).unwrap(),
            Needs {
                review: true,
                person: None
            }
        );
        let person = land(Review::Required, &["AGENTS.md"]);
        let error = needs(Some(&person), Base::Same, || Err("no diff".to_string())).unwrap_err();
        assert_eq!(error, "no diff");
    }

    #[cfg(unix)]
    mod approvals {
        use super::super::*;
        use crate::review::tests::{branch_repo, run_git};

        const TREE: &str = "1111111111111111111111111111111111111111";
        const TIP: &str = "2222222222222222222222222222222222222222";

        fn note(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
            let mut value = serde_json::json!({
                "schema": "sykli-approval.v1", "tree": TREE,
                "head": "3333333333333333333333333333333333333333", "base": TIP,
                "why": "the person read it", "by": "Widget Test <widget@example.invalid>",
                "at": 1,
            });
            edit(&mut value);
            value.to_string().into_bytes()
        }

        #[test]
        fn an_approval_counts_only_for_its_tree_against_exactly_the_tip() {
            assert_eq!(kept(None, TREE, TIP), Kept::None);
            let good = note(|_| {});
            let Kept::Approved(approval) = kept(Some(&good), TREE, TIP) else {
                panic!("{:?}", kept(Some(&good), TREE, TIP));
            };
            assert_eq!(approval.why, "the person read it");
            let elsewhere = note(|value| value["base"] = "4".repeat(40).into());
            assert!(matches!(
                kept(Some(&elsewhere), TREE, TIP),
                Kept::Elsewhere(_)
            ));
            for (label, bytes, said) in [
                ("not JSON", b"approved".to_vec(), "not an approval"),
                (
                    "another schema",
                    note(|value| value["schema"] = "sykli-review.v1".into()),
                    "schema",
                ),
                (
                    "another tree",
                    note(|value| value["tree"] = "5".repeat(40).into()),
                    "another tree",
                ),
                (
                    "no reason",
                    note(|value| value["why"] = " ".into()),
                    "no reason",
                ),
                ("no one", note(|value| value["by"] = "".into()), "no one"),
                (
                    "a base that is no object id",
                    note(|value| value["base"] = "ab".repeat(10).replace('b', "\u{e9}").into()),
                    "object id",
                ),
                (
                    "a head that is no object id",
                    note(|value| value["head"] = "HEAD".into()),
                    "object id",
                ),
                (
                    "a field missing",
                    note(|value| {
                        value.as_object_mut().unwrap().remove("base");
                    }),
                    "not an approval",
                ),
            ] {
                match kept(Some(&bytes), TREE, TIP) {
                    Kept::Unreadable(why) => assert!(why.contains(said), "{label}: {why}"),
                    other => panic!("{label}: {other:?}"),
                }
            }
        }

        /// Ids are shortened for messages by characters, so text that is
        /// no id cannot cut a character in two.
        #[test]
        fn a_short_id_never_splits_a_character() {
            assert_eq!(short(&"a".repeat(40)), "a".repeat(12));
            assert_eq!(short("abc"), "abc");
            let wide = "\u{e9}".repeat(20);
            assert_eq!(short(&wide), "\u{e9}".repeat(12));
            let mixed = format!("{}\u{e9}", "a".repeat(11));
            assert_eq!(short(&format!("{mixed}tail")), mixed);
        }

        #[test]
        fn approve_keeps_a_note_on_the_tree_with_every_field() {
            let root = branch_repo("approve-note");
            let record = approve(&root, "refs/remotes/origin/main", "read it, fine").unwrap();
            let git = |args: &[&str]| crate::review::git(&root, args).unwrap();
            let tree = git(&["rev-parse", "HEAD^{tree}"]);
            let note = git(&["notes", "--ref", NOTES, "show", &tree]);
            let note: serde_json::Value = serde_json::from_str(&note).unwrap();
            assert_eq!(note["schema"], "sykli-approval.v1");
            assert_eq!(note["tree"], tree.as_str());
            assert_eq!(note["head"], git(&["rev-parse", "HEAD"]).as_str());
            assert_eq!(
                note["base"],
                git(&["rev-parse", "refs/remotes/origin/main"]).as_str()
            );
            assert_eq!(note["why"], "read it, fine");
            assert_eq!(note["by"], "Widget Test <widget@example.invalid>");
            assert!(note["at"].as_u64().unwrap() > 0);
            assert_eq!(serde_json::to_value(&record).unwrap(), note);
            assert_eq!(
                kept(
                    Some(note.to_string().as_bytes()),
                    &tree,
                    &git(&["rev-parse", "refs/remotes/origin/main"])
                ),
                Kept::Approved(record)
            );
        }

        /// What is approved is one commit, resolved once: its tree and its
        /// merge base are that commit's, wherever HEAD goes meanwhile.
        #[test]
        fn an_approval_is_of_one_commit_resolved_once() {
            let root = branch_repo("approve-one-commit");
            let git = |args: &[&str]| crate::review::git(&root, args).unwrap();
            let approved = git(&["rev-parse", "HEAD"]);
            run_git(&root, &["checkout", "--quiet", "-b", "other", "HEAD~1"]);
            std::fs::write(root.join("other.txt"), "other\n").unwrap();
            run_git(&root, &["add", "-A"]);
            run_git(&root, &["commit", "-q", "-m", "other"]);
            let record =
                approve_commit(&root, &approved, "refs/remotes/origin/main", "read it").unwrap();
            assert_eq!(record.head, approved);
            assert_eq!(
                record.tree,
                git(&["rev-parse", &format!("{approved}^{{tree}}")])
            );
            assert_ne!(record.tree, git(&["rev-parse", "HEAD^{tree}"]));
            assert_eq!(
                record.base,
                git(&["merge-base", "refs/remotes/origin/main", &approved])
            );
        }

        #[test]
        fn approve_refuses_what_is_not_a_commit_to_approve() {
            let root = branch_repo("approve-refusals");
            std::fs::write(root.join("new.txt"), "edited\n").unwrap();
            let error = approve(&root, "refs/remotes/origin/main", "why").unwrap_err();
            assert!(error.contains("commit first"), "{error}");
            run_git(&root, &["checkout", "--quiet", "--", "new.txt"]);
            // Empty, so the person's own settings cannot name one.
            run_git(&root, &["config", "user.name", ""]);
            let error = approve(&root, "refs/remotes/origin/main", "why").unwrap_err();
            assert!(error.contains("user.name"), "{error}");
            run_git(&root, &["config", "user.name", "Widget Test"]);
            run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
            let error = approve(&root, "refs/remotes/origin/main", "why").unwrap_err();
            assert!(error.contains("nothing to approve"), "{error}");
            let error = approve(&root, "refs/remotes/origin/gone", "why").unwrap_err();
            assert!(error.contains("fetch it first"), "{error}");
        }

        #[test]
        fn only_a_person_approves() {
            let error = crate::review::person_at_terminal_to(
                "approves a change",
                &|name| name == "CLAUDECODE",
                Ok(None),
                true,
            )
            .unwrap_err();
            assert!(error.contains("only a person approves a change"), "{error}");
            assert!(error.contains("CLAUDECODE"), "{error}");
            let above = Ok(Some("codex (pid 7)".to_string()));
            let error =
                crate::review::person_at_terminal_to("approves a change", &|_| false, above, true)
                    .unwrap_err();
            assert!(error.contains("codex (pid 7)"), "{error}");
            assert!(
                crate::review::person_at_terminal_to(
                    "approves a change",
                    &|_| false,
                    Ok(None),
                    false
                )
                .is_err()
            );
            assert!(
                crate::review::person_at_terminal_to(
                    "approves a change",
                    &|_| false,
                    Ok(None),
                    true
                )
                .is_ok()
            );
        }
    }
}
