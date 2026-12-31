//! Hermetic tests for `sykli review --pr N` and `sykli status --pr N --json`
//! (WP-13 slice 1): a bare origin in a temporary directory, a pull request
//! ref pushed to it, a fake `gh` on PATH that logs its argv and answers
//! canned JSON, and a fake `codex` reviewer outside every temporary
//! directory. No real GitHub and no real pull request is ever touched.
#![cfg(unix)]

#[path = "support/prworld.rs"]
mod prworld;

use prworld::{ADVISORY, REVIEWS, World, exit, text};
use std::fs;

fn note_level(note: &str) -> String {
    let note: serde_json::Value = serde_json::from_str(note).unwrap();
    note["level"].as_str().unwrap().to_string()
}

#[test]
fn review_pr_publishes_the_note_and_posts_one_parseable_comment() {
    let world = World::new("happy");
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 0);

    // The note is on the head tree, here and published to the shared ref.
    let local = world.local_note(&world.head_tree()).expect("a local note");
    let record: serde_json::Value = serde_json::from_str(&local).unwrap();
    assert_eq!(record["schema"], "sykli-review.v1");
    assert_eq!(record["level"], "fine");
    assert_eq!(record["head"], serde_json::json!(world.head()));
    assert_eq!(record["base"], serde_json::json!(world.base()));
    assert_eq!(record["tree"], serde_json::json!(world.head_tree()));
    let remote = world
        .remote_note(&world.head_tree())
        .expect("a published note");
    assert_eq!(note_level(&remote), "fine");
    assert!(
        world.remote_notes().contains(REVIEWS),
        "remote notes: {}",
        world.remote_notes()
    );

    // One verdict comment, posted through gh with the parseable block.
    let log = world.gh_log();
    assert_eq!(log.matches("pr comment").count(), 1, "{log}");
    let comment = world.last_comment();
    assert!(
        comment.starts_with("<!-- sykli-verdict:v1 -->\n"),
        "{comment}"
    );
    assert!(comment.contains("## sykli review: fine\n"), "{comment}");
    assert!(
        comment.contains(&format!(
            "head: {} base: {} (fresh)\n",
            &world.head()[..12],
            &world.base()[..12]
        )),
        "{comment}"
    );
    assert!(
        comment.contains("findings: 0 blocking · 0 look\n"),
        "{comment}"
    );
    assert!(
        comment.ends_with("<!-- /sykli-verdict:v1 -->\n"),
        "{comment}"
    );

    // The review ran in a worktree of its own, removed after: the clone
    // lists only its own worktree, and the PR head ref was fetched.
    let worktrees = prworld::git(&world.work, &["worktree", "list", "--porcelain"]);
    assert_eq!(worktrees.matches("worktree ").count(), 1, "{worktrees}");
    let fetched = prworld::git(&world.work, &["rev-parse", "refs/sykli/pr/332/head"]);
    assert_eq!(fetched, world.head());
    assert_eq!(world.reviews(), 1);
    world.done();
}

#[test]
fn a_blocking_review_exits_1_and_comments_blocking() {
    let world = World::new("blocking");
    let out = world.sykli(
        &["review", "--pr", "332"],
        &[(
            "FAKE_REPLY",
            "- [blocking] file.txt:1: wrong.\nREVIEW: blocking",
        )],
    );
    exit(&out, 1);
    let comment = world.last_comment();
    assert!(comment.contains("## sykli review: blocking\n"), "{comment}");
    assert!(
        comment.contains("findings: 1 blocking · 0 look\n"),
        "{comment}"
    );
    // A blocking review still blocks landing: re-review is missing, and the
    // gate is unproven in this clone (no run of the head yet).
    assert!(comment.contains("missing: re-review, gate\n"), "{comment}");
    let remote = world
        .remote_note(&world.head_tree())
        .expect("a published note");
    assert_eq!(note_level(&remote), "blocking");
    world.done();
}

#[test]
fn a_fork_pr_is_advisory_only() {
    let world = World::new("fork");
    world.set_cross(true);
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 0);
    let said = text(&out.stderr);
    assert!(said.contains("advisory only"), "{said}");
    assert!(said.contains("skipped"), "{said}");
    // No comment, no publication.
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    assert_eq!(world.remote_notes(), "");
    // The note is kept locally, but under the advisory ref — never the
    // shared review ref a gated push could publish as landing evidence.
    assert!(world.local_note(&world.head_tree()).is_none());
    assert!(
        world.local_note_in(ADVISORY, &world.head_tree()).is_some(),
        "the advisory note is kept locally"
    );
    world.done();

    // A blocking verdict on a fork still fails the workflow check.
    let world = World::new("fork-blocking");
    world.set_cross(true);
    let out = world.sykli(
        &["review", "--pr", "332"],
        &[(
            "FAKE_REPLY",
            "- [blocking] file.txt:1: wrong.\nREVIEW: blocking",
        )],
    );
    exit(&out, 1);
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    assert_eq!(world.remote_notes(), "");
    world.done();
}

#[test]
fn a_fork_review_under_tend_create_only_keeps_the_advisory_ref() {
    let world = World::new("fork-create-only");
    world.set_cross(true);
    // The tend reviewer's create-only path (SYKLI_TEND_CREATE_ONLY) must
    // write to the ref the record belongs to — the advisory ref for a fork —
    // never the hardcoded shared review ref (review finding 2026-12-29).
    let out = world.sykli(
        &["review", "--pr", "332"],
        &[("SYKLI_TEND_CREATE_ONLY", "1")],
    );
    exit(&out, 0);
    assert!(world.local_note(&world.head_tree()).is_none());
    assert!(
        world.local_note_in(ADVISORY, &world.head_tree()).is_some(),
        "the advisory note is kept locally"
    );
    assert_eq!(world.remote_notes(), "");
    world.done();
}

#[test]
fn an_unresolvable_pr_exits_2_without_writing_anything() {
    let world = World::new("unresolvable");
    let out = world.sykli(&["review", "--pr", "332"], &[("FAKE_GH_VIEW_EXIT", "1")]);
    exit(&out, 2);
    assert!(
        text(&out.stderr).contains("no review happened"),
        "{}",
        text(&out.stderr)
    );
    assert!(world.local_note(&world.head_tree()).is_none());
    assert_eq!(world.remote_notes(), "");
    assert!(!world.gh_log().contains("pr comment"));
    // The fetch never ran: no PR ref was created.
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "refs/sykli/pr/332/head"])
        .current_dir(&world.work)
        .output()
        .unwrap();
    assert!(!out.status.success(), "the PR ref should not exist");
    world.done();
}

#[test]
fn a_pr_that_moved_during_resolution_is_refused() {
    let world = World::new("moved");
    // gh reports a head that is not what refs/pull/332/head resolves to.
    let view = serde_json::json!({
        "number": 332, "state": "OPEN", "baseRefName": "main",
        "baseRefOid": world.base(), "headRefOid": world.base(),
        "isCrossRepository": false,
        "url": "https://github.com/false-systems/sykli/pull/332",
    });
    fs::write(
        world.gh_dir.join("pr-view.json"),
        serde_json::to_string(&view).unwrap(),
    )
    .unwrap();
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    assert!(
        text(&out.stderr).contains("moved during resolution"),
        "{}",
        text(&out.stderr)
    );
    assert!(world.local_note(&world.head_tree()).is_none());
    assert!(!world.gh_log().contains("pr comment"));
    world.done();
}

#[test]
fn a_failed_comment_is_a_visible_failure() {
    let world = World::new("comment-fails");
    let out = world.sykli(&["review", "--pr", "332"], &[("FAKE_GH_COMMENT_EXIT", "1")]);
    exit(&out, 2);
    assert!(
        text(&out.stderr).contains("verdict comment could not be posted"),
        "{}",
        text(&out.stderr)
    );
    // The note was published before the comment was attempted.
    assert!(world.remote_note(&world.head_tree()).is_some());
    world.done();
}

#[test]
fn a_failed_publication_posts_no_comment() {
    let world = World::new("publish-fails");
    // The remote refuses writes (recursively: git writes into its
    // subdirectories): fetches still read, the push of the notes fails.
    let origin = world.origin();
    let readonly = std::process::Command::new("chmod")
        .args(["-R", "a-w"])
        .arg(&origin)
        .output()
        .unwrap();
    assert!(readonly.status.success());
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("could not be published"), "{said}");
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    let restore = std::process::Command::new("chmod")
        .args(["-R", "u+w"])
        .arg(&origin)
        .output()
        .unwrap();
    assert!(restore.status.success());
    world.done();
}

#[test]
fn every_run_reviews_fresh() {
    // A CI re-run (workflow_dispatch) must produce a fresh note: the kept
    // note does not answer, the reviewer starts again, a second comment is
    // posted.
    let world = World::new("rerun");
    let first = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&first, 0);
    let first_note = world.local_note(&world.head_tree()).unwrap();
    let second = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&second, 0);
    assert_eq!(world.reviews(), 2, "the kept note must not answer a re-run");
    assert_eq!(world.gh_log().matches("pr comment").count(), 2);
    let second_note = world.local_note(&world.head_tree()).unwrap();
    let first: serde_json::Value = serde_json::from_str(&first_note).unwrap();
    let second: serde_json::Value = serde_json::from_str(&second_note).unwrap();
    assert_eq!(first["head"], second["head"]);
    assert!(
        second["at"].as_u64().unwrap() >= first["at"].as_u64().unwrap(),
        "a fresh note is recorded no earlier than the one it replaces"
    );
    world.done();
}

#[test]
fn status_pr_reports_a_fresh_review_gate_and_ci() {
    let world = World::new("status-happy");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);
    exit(&world.sykli(&["run", "sykli.json"], &[]), 0);
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["schema"], "sykli-status-pr.v1");
    assert_eq!(doc["pr"], 332);
    assert_eq!(doc["head"], serde_json::json!(world.head()));
    assert_eq!(doc["base"], serde_json::json!(world.base()));
    assert_eq!(doc["head_tree"], serde_json::json!(world.head_tree()));
    assert_eq!(doc["review"]["state"], "fresh");
    assert_eq!(doc["review"]["level"], "fine");
    assert_eq!(doc["review"]["findings"]["blocking"], 0);
    assert_eq!(doc["review"]["findings"]["look"], 0);
    assert_eq!(
        doc["review"]["note_tree"],
        serde_json::json!(world.head_tree())
    );
    assert!(doc["review"]["at"].as_u64().unwrap() > 0);
    assert_eq!(doc["review"]["overruled"], false);
    assert_eq!(doc["gate"]["state"], "proven");
    assert!(
        doc["gate"]["receipt"]
            .as_str()
            .is_some_and(|receipt| receipt.starts_with("rcpt_")),
        "{}",
        doc["gate"]
    );
    assert_eq!(doc["ci"]["state"], "green");
    assert_eq!(doc["missing"], serde_json::json!([]));
    assert_eq!(doc["warnings"], serde_json::json!([]));
    world.done();
}

#[test]
fn status_pr_reads_stale_when_the_base_moved() {
    let world = World::new("status-stale");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);
    // The base branch moves ahead; gh reports the new tip.
    prworld::git(&world.work, &["checkout", "--quiet", "main"]);
    fs::write(world.work.join("file.txt"), "ok one\nok base\n").unwrap();
    prworld::commit(&world.work, "base moves");
    prworld::git(&world.work, &["push", "--quiet", "origin", "main"]);
    prworld::git(&world.work, &["checkout", "--quiet", "pr-work"]);
    world.refresh();
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["review"]["state"], "stale", "{doc}");
    assert_eq!(doc["review"]["level"], "fine");
    assert!(
        doc["missing"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("re-review")),
        "{doc}"
    );
    world.done();
}

#[test]
fn status_pr_reads_unknown_unreviewed_and_unreadable() {
    let world = World::new("status-states");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);

    // A clone that has not fetched notes cannot see the review: unknown.
    let other = world.clone("other");
    let out = world.sykli_in(&other, &["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["review"]["state"], "unknown", "{doc}");
    assert!(doc["review"]["level"].is_null());
    assert!(doc["review"]["findings"].is_null(), "{doc}");
    assert!(
        doc["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap_or("").contains("not fetched")),
        "{doc}"
    );

    // The notes ref here, but no note on the head tree: unreviewed.
    prworld::git(
        &world.work,
        &["notes", "--ref", REVIEWS, "remove", &world.head_tree()],
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["review"]["state"], "unreviewed", "{doc}");
    assert!(doc["review"]["level"].is_null());
    assert!(doc["review"]["findings"].is_null(), "{doc}");

    // A note that is not a review: unreadable, never fine.
    prworld::git(
        &world.work,
        &[
            "notes",
            "--ref",
            REVIEWS,
            "add",
            "-f",
            "-m",
            "not json",
            &world.head_tree(),
        ],
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["review"]["state"], "unreadable", "{doc}");
    assert!(doc["review"]["level"].is_null());
    assert!(doc["review"]["findings"].is_null(), "{doc}");
    assert!(
        doc["missing"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("re-review")),
        "{doc}"
    );
    world.done();
}

#[test]
fn status_pr_publishes_no_proof_envelope_under_the_shadow_gate() {
    let world = World::new("status-read-only");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);
    exit(&world.sykli(&["run", "sykli.json"], &[]), 0);
    // The CL-02-S shadow gates ask for proof envelopes and the v2 document;
    // a read-only command publishes nothing and keeps the stable v1 shape,
    // whatever the environment says (review finding 2026-12-29).
    let out = world.sykli(
        &["status", "--pr", "332", "--json"],
        &[
            ("SYKLI_PROOF_ENVELOPES", "1"),
            ("SYKLI_COMMIT_STATUS_V2", "1"),
        ],
    );
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["schema"], "sykli-status-pr.v1", "{doc}");
    assert_eq!(doc["gate"]["state"], "proven", "{doc}");
    let proofs = world.work.join(".git").join("sykli").join("proofs");
    assert!(
        !proofs.exists(),
        "status --pr published proof envelopes under {proofs:?}"
    );
    world.done();
}

#[test]
fn status_pr_reads_unknown_when_the_check_runs_answer_cannot_establish_coverage() {
    let world = World::new("status-ci-total");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);
    // No usable total_count: coverage cannot be established, so unknown with
    // a warning — never green by default (review finding 2026-12-29).
    world.set_check_runs(
        r#"{"check_runs":[{"name":"Gate","status":"completed","conclusion":"success"}]}"#,
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ci"]["state"], "unknown", "{doc}");
    assert!(
        doc["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap_or("").contains("total_count")),
        "{doc}"
    );
    // Fewer in total than runs listed: an inconsistent answer, unknown too.
    world.set_check_runs(
        r#"{"total_count":1,"check_runs":[{"name":"A","status":"completed","conclusion":"success"},{"name":"B","status":"completed","conclusion":"success"}]}"#,
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ci"]["state"], "unknown", "{doc}");
    world.done();
}

#[test]
fn a_publication_that_would_clobber_a_remote_review_is_refused() {
    let world = World::new("publish-clobber");
    // The remote holds a review of another tree; this clone holds a
    // conflicting local note for the same tree. Publishing the whole ref
    // after the `ours` merge would overwrite the remote's review (review
    // finding 2026-12-29): the publication is refused, visibly, and no
    // comment is posted over it.
    let other_tree = prworld::git(
        &world.work,
        &["rev-parse", &format!("{}^{{tree}}", world.base())],
    );
    let other_tree = other_tree.trim().to_string();
    prworld::git(
        &world.work,
        &[
            "notes",
            "--ref",
            REVIEWS,
            "add",
            "-m",
            "local stale note",
            &other_tree,
        ],
    );
    prworld::git(
        &world.origin(),
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "notes",
            "--ref",
            REVIEWS,
            "add",
            "-m",
            "remote newer review",
            &other_tree,
        ],
    );
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("refusing to publish"), "{said}");
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    // The remote's review is untouched.
    let remote = prworld::git(
        &world.origin(),
        &["notes", "--ref", REVIEWS, "show", &other_tree],
    );
    assert_eq!(remote.trim(), "remote newer review");
    world.done();
}

#[test]
fn a_rename_shaped_clobber_is_refused() {
    let world = World::new("publish-rename");
    // Shared history: a review note at the base tree, pushed to origin.
    let base_tree = prworld::git(
        &world.work,
        &["rev-parse", &format!("{}^{{tree}}", world.base())],
    );
    let base_tree = base_tree.trim().to_string();
    prworld::git(
        &world.work,
        &[
            "notes",
            "--ref",
            REVIEWS,
            "add",
            "-m",
            "remote review text",
            &base_tree,
        ],
    );
    prworld::git(&world.work, &["push", "--quiet", "origin", REVIEWS]);
    // This clone deletes that note and keeps an identical note at another
    // tree. With rename detection on, the diff of the fetched and local
    // refs reports the deleted remote note as a rename to the similar
    // local one (R100), which an M/D-only guard lets through — publishing
    // would erase the remote's review (review finding 2026-12-29).
    prworld::git(
        &world.work,
        &["notes", "--ref", REVIEWS, "remove", &base_tree],
    );
    let other = prworld::git(
        &world.work,
        &["hash-object", "-w", "-t", "tree", "/dev/null"],
    );
    let other = other.trim().to_string();
    prworld::git(
        &world.work,
        &[
            "notes",
            "--ref",
            REVIEWS,
            "add",
            "-m",
            "remote review text",
            &other,
        ],
    );
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("refusing to publish"), "{said}");
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    // The remote's review is untouched.
    let remote = prworld::git(
        &world.origin(),
        &["notes", "--ref", REVIEWS, "show", &base_tree],
    );
    assert_eq!(remote.trim(), "remote review text");
    world.done();
}

#[test]
fn a_divergent_pushurl_is_refused_before_any_publication() {
    let world = World::new("pushurl");
    // Publication pushes to the remote NAME, which git resolves through
    // pushurl: without the check the notes would go to another repository
    // while the command reported delivery on this PR (review finding
    // 2026-12-29). The other repository is rewritten to the local bare repo
    // as well (--add: a second insteadOf value), so even a regression never
    // touches the network.
    let origin = world.origin();
    prworld::git(
        &world.work,
        &[
            "config",
            "remote.origin.pushurl",
            "https://github.com/other/repo",
        ],
    );
    prworld::git(
        &world.work,
        &[
            "config",
            "--add",
            &format!("url.{}.insteadOf", origin.display()),
            "https://github.com/other/repo",
        ],
    );
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("pushurl"), "{said}");
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    assert_eq!(world.remote_notes(), "");
    // Refused before the review ran: no local note either.
    assert!(world.local_note(&world.head_tree()).is_none());
    world.done();
}

#[test]
fn a_matching_pushurl_still_publishes() {
    let world = World::new("pushurl-ok");
    prworld::git(
        &world.work,
        &[
            "config",
            "remote.origin.pushurl",
            "https://github.com/false-systems/sykli",
        ],
    );
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 0);
    assert!(world.local_note(&world.head_tree()).is_some());
    assert!(world.remote_notes().contains(REVIEWS));
    world.done();
}

#[test]
fn a_note_replaced_during_publication_posts_no_comment() {
    let world = World::new("note-replaced");
    // A concurrent review replaces this run's note on the head tree in the
    // window between the write lease and the publication lease. The run
    // must notice on read-back, post no comment over the other review's
    // verdict, and fail said (review finding 2026-12-29).
    world.plant_git_replacing_the_note_on_push();
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("replaced by another review"), "{said}");
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    world.done();
}

#[test]
fn a_note_replaced_while_the_comment_is_built_posts_no_comment() {
    let world = World::new("note-replaced-during-comment");
    // A concurrent review replaces the note AFTER this run published and
    // verified it, while the verdict comment is being built: the fake gh
    // flips the kept record's level on its `pr view` answer, which is what
    // status resolution reads. The comment must be judged from this run's
    // own record in memory, and the replacement must be caught before
    // delivery — no comment carrying another review's verdict with this
    // run's exit code (review finding 2026-12-29).
    let out = world.sykli(&["review", "--pr", "332"], &[("FAKE_GH_REPLACE_NOTE", "1")]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("replaced by another review"), "{said}");
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    world.done();
}

#[test]
fn status_pr_in_a_partial_clone_writes_no_objects() {
    let world = World::new("partial");
    // A partial clone (promisor remote) missing the pull request head
    // commit: a read must not lazily fetch it into the object database —
    // the command's contract is read-only (review finding 2026-12-29).
    // Built by hand from the origin's loose objects minus the head commit.
    let head = prworld::git(&world.origin(), &["rev-parse", "refs/pull/332/head"]);
    let head = head.trim().to_string();
    let partial = world.dir.join("partial");
    prworld::git(&world.dir, &["init", "--quiet", "partial"]);
    let objects = world.origin().join("objects");
    for entry in fs::read_dir(&objects).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_str().unwrap().to_string();
        if name.len() != 2 {
            continue; // info, pack
        }
        let target = partial.join(".git/objects").join(&name);
        fs::create_dir_all(&target).unwrap();
        for object in fs::read_dir(entry.path()).unwrap() {
            let object = object.unwrap();
            let oid = format!("{}{}", name, object.file_name().to_str().unwrap());
            if oid == head {
                continue;
            }
            fs::copy(object.path(), target.join(object.file_name())).unwrap();
        }
    }
    let main_oid = prworld::git(&world.origin(), &["rev-parse", "main"]);
    fs::create_dir_all(partial.join(".git/refs/heads")).unwrap();
    fs::write(
        partial.join(".git/refs/heads/main"),
        format!("{}\n", main_oid.trim()),
    )
    .unwrap();
    fs::write(partial.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let origin = world.origin();
    prworld::git(
        &partial,
        &[
            "config",
            "remote.origin.url",
            "https://github.com/false-systems/sykli",
        ],
    );
    prworld::git(
        &partial,
        &[
            "config",
            &format!("url.{}.insteadOf", origin.display()),
            "https://github.com/false-systems/sykli",
        ],
    );
    prworld::git(&partial, &["config", "remote.origin.promisor", "true"]);
    prworld::git(
        &partial,
        &["config", "remote.origin.partialclonefilter", "blob:none"],
    );
    let packs = |root: &std::path::Path| {
        fs::read_dir(root.join(".git/objects/pack"))
            .map(|entries| {
                entries
                    .filter(|entry| {
                        entry
                            .as_ref()
                            .map(|entry| entry.path().extension().is_some_and(|ext| ext == "pack"))
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0)
    };
    let packs_before = packs(&partial);
    let out = world.sykli_in(&partial, &["status", "--pr", "332", "--json"], &[]);
    if !real_git_at_least_2_45() {
        // Git older than 2.45 ignores GIT_NO_LAZY_FETCH, so the command
        // refuses the clone instead of risking a lazy fetch (review
        // finding 2026-12-29); the refusal is the correct behavior there.
        exit(&out, 2);
        let said = text(&out.stderr);
        assert!(said.contains("partial"), "{said}");
        assert!(said.contains("2.45"), "{said}");
        world.done();
        return;
    }
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["schema"], "sykli-status-pr.v1", "{doc}");
    // The head tree came from the bounded gh api read, not from a lazy
    // fetch: no pack was written and the missing object is still missing.
    assert_eq!(packs(&partial), packs_before, "a lazy fetch wrote a pack");
    let head_object = partial
        .join(".git/objects")
        .join(&head[..2])
        .join(&head[2..]);
    assert!(!head_object.exists(), "a lazy fetch wrote the head commit");
    // Fail-closed visibility: what cannot be read locally is said.
    assert!(
        !doc["warnings"].as_array().unwrap().is_empty(),
        "expected warnings for what the partial clone cannot read: {doc}"
    );
    world.done();
}

#[test]
fn status_pr_from_a_subdirectory_judges_the_root_contract() {
    let world = World::new("subdir");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);
    exit(&world.sykli(&["run", "sykli.json"], &[]), 0);
    // Invoked from a subdirectory, the command must judge the same root
    // contract as from the root: resolve_contract checks existence relative
    // to the cwd and would miss a root sykli.json (review finding
    // 2026-12-29).
    let subdir = world.work.join("sub");
    fs::create_dir_all(&subdir).unwrap();
    let out = world.sykli_in(&subdir, &["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["gate"]["state"], "proven", "{doc}");
    assert!(
        !doc["missing"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("gate")),
        "{doc}"
    );
    world.done();
}

#[test]
fn a_remote_url_with_embedded_credentials_is_never_echoed() {
    let world = World::new("credentials");
    // A configured URL can carry embedded credentials; refusal messages must
    // not echo it into terminal or CI logs (review finding 2026-12-29).
    prworld::git(
        &world.work,
        &[
            "remote",
            "set-url",
            "origin",
            "https://user:secret-token@github.com/false-systems/sykli",
        ],
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("not a recognized GitHub URL"), "{said}");
    assert!(!said.contains("secret-token"), "{said}");
    assert!(!said.contains("user:"), "{said}");
    world.done();
}

#[test]
fn a_concealed_divergent_pushurl_is_refused() {
    let world = World::new("pushurl-multi");
    // pushurl is multi-valued and git pushes to ALL of them: a matching
    // LAST value must not conceal an earlier divergent one (`git config
    // --get` returns only the last) (review finding 2026-12-29). Both are
    // rewritten to the local bare repo, so even a regression stays offline.
    let origin = world.origin();
    for url in [
        "https://github.com/other/repo",
        "https://github.com/false-systems/sykli",
    ] {
        prworld::git(
            &world.work,
            &["config", "--add", "remote.origin.pushurl", url],
        );
        prworld::git(
            &world.work,
            &[
                "config",
                "--add",
                &format!("url.{}.insteadOf", origin.display()),
                url,
            ],
        );
    }
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("pushurl"), "{said}");
    assert_eq!(world.remote_notes(), "");
    assert!(world.local_note(&world.head_tree()).is_none());
    world.done();
}

#[test]
fn a_partial_clone_on_an_old_git_is_refused() {
    let world = World::new("partial-old-git");
    // GIT_NO_LAZY_FETCH is honored only by git 2.45+; on an older git a
    // partial clone cannot keep the read-only contract, so the command
    // refuses rather than silently fetching on reads (review finding
    // 2026-12-29). The fake git reports 2.39 and delegates the rest.
    prworld::git(
        &world.work,
        &["config", "extensions.partialclone", "origin"],
    );
    world.plant_git_version("2.44.0");
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("partial"), "{said}");
    assert!(said.contains("2.45"), "{said}");
    world.done();
}

#[test]
fn a_partial_clone_on_a_new_git_is_judged() {
    let world = World::new("partial-new-git");
    // The same partial-clone marker on a git that honors GIT_NO_LAZY_FETCH:
    // the command runs and says what it cannot read. On an older
    // installation the command correctly refuses instead, so the expectation
    // follows the real git's version (review finding 2026-12-29).
    prworld::git(
        &world.work,
        &["config", "extensions.partialclone", "origin"],
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    if real_git_at_least_2_45() {
        exit(&out, 0);
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(doc["schema"], "sykli-status-pr.v1", "{doc}");
    } else {
        exit(&out, 2);
        assert!(
            text(&out.stderr).contains("partial"),
            "{}",
            text(&out.stderr)
        );
    }
    world.done();
}

/// Whether the real git honors GIT_NO_LAZY_FETCH (2.45+), so a test can
/// expect the refusal on older installations instead of failing there.
fn real_git_at_least_2_45() -> bool {
    let out = std::process::Command::new("git")
        .arg("version")
        .output()
        .expect("git runs");
    let version = text(&out.stdout);
    version
        .split_whitespace()
        .nth(2)
        .and_then(|v| {
            let mut parts = v.split('.').filter_map(|n| n.parse::<u32>().ok());
            match (parts.next(), parts.next()) {
                (Some(major), Some(minor)) => Some((major, minor)),
                _ => None,
            }
        })
        .is_some_and(|(major, minor)| (major, minor) >= (2, 45))
}

#[test]
fn a_partial_clone_marked_only_by_a_promisor_boolean_is_refused_on_old_git() {
    let world = World::new("partial-boolean");
    // No extensions marker: only remote.origin.promisor, spelled `yes` —
    // a git boolean the detector must honor (review finding 2026-12-29).
    prworld::git(&world.work, &["config", "remote.origin.promisor", "yes"]);
    world.plant_git_version("2.44.0");
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 2);
    assert!(
        text(&out.stderr).contains("partial"),
        "{}",
        text(&out.stderr)
    );
    world.done();
}

#[test]
fn a_partial_clone_marked_by_a_valueless_promisor_key_is_refused_on_old_git() {
    let world = World::new("partial-valueless");
    // A valueless key in the config file reads as boolean true in git,
    // and `git config --get-regexp` prints it with no value at all — the
    // detector must not pass the key name itself to the boolean parse
    // (review finding 2026-12-29).
    let config = world.work.join(".git/config");
    let mut contents = fs::read_to_string(&config).unwrap();
    contents.push_str("\n[remote \"origin\"]\n\tpromisor\n");
    fs::write(&config, contents).unwrap();
    // Sanity: real git reads the key as true and prints it valueless.
    let seen = prworld::git(
        &world.work,
        &["config", "--get-regexp", "^remote\\..*\\.promisor$"],
    );
    assert_eq!(seen.trim(), "remote.origin.promisor", "{seen:?}");
    world.plant_git_version("2.44.0");
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("partial"), "{said}");
    assert!(said.contains("2.45"), "{said}");
    world.done();
}

#[test]
fn status_pr_reads_the_ci_states() {
    let world = World::new("status-ci");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);

    world.set_check_runs(
        r#"{"total_count":1,"check_runs":[{"name":"Gate","status":"completed","conclusion":"failure"}]}"#,
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ci"]["state"], "failing", "{doc}");
    assert!(
        doc["missing"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("ci"))
    );

    world.set_check_runs(
        r#"{"total_count":1,"check_runs":[{"name":"Gate","status":"in_progress","conclusion":null}]}"#,
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ci"]["state"], "pending", "{doc}");

    // An unread answer is unknown with a warning, never green.
    let out = world.sykli(
        &["status", "--pr", "332", "--json"],
        &[("FAKE_GH_API_EXIT", "1")],
    );
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ci"]["state"], "unknown", "{doc}");
    assert!(
        doc["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap_or("").contains("CI checks")),
        "{doc}"
    );
    world.done();
}

#[test]
fn status_pr_judges_the_owner_word() {
    let world = World::with("status-person", prworld::CONTRACT_PERSON, "ok two\n");
    exit(&world.sykli(&["review", "--pr", "332"], &[]), 0);
    // The change touches file.txt, which land.person covers, and no
    // approval note answers: the owner's word is missing.
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        doc["missing"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("owner-word")),
        "{doc}"
    );
    // A person's approval of the head tree against this base answers it.
    world.approve_as_a_person(&world.base());
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        !doc["missing"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("owner-word")),
        "{doc}"
    );
    world.done();
}

#[test]
fn status_pr_outside_a_repository_exits_2() {
    let world = World::new("status-norepo");
    let out = world.sykli_in(Path::new("/"), &["status", "--pr", "332", "--json"], &[]);
    exit(&out, 2);
    world.done();
}

#[test]
fn a_remote_that_is_not_a_github_url_is_refused() {
    let world = World::new("non-github-remote");
    // A local-path remote (or an SSH alias, another host) must not be left
    // for `gh` to resolve itself: that can answer another repository's pull
    // request (review finding 2026-12-29). Both commands refuse, exit 2,
    // before any gh call.
    prworld::git(
        &world.work,
        &["remote", "set-url", "origin", "../origin.git"],
    );
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 2);
    assert!(
        text(&out.stderr).contains("not a recognized GitHub URL"),
        "{}",
        text(&out.stderr)
    );
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 2);
    assert!(
        text(&out.stderr).contains("not a recognized GitHub URL"),
        "{}",
        text(&out.stderr)
    );
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());
    world.done();
}

#[test]
fn gh_is_pinned_to_the_repository_the_remote_names() {
    let world = World::new("repo-pin");
    // The world's origin names the GitHub repository (rewritten to the local
    // bare repo for git). Every `gh pr` call must carry `--repo` so gh cannot
    // pick another repository's PR in a multi-remote clone; every `gh api`
    // call must NOT — the installed gh api rejects the flag (review finding
    // 2026-12-29), and names the repository in the endpoint instead.
    let out = world.sykli(&["review", "--pr", "332"], &[]);
    exit(&out, 0);
    let out = world.sykli(&["status", "--pr", "332", "--json"], &[]);
    exit(&out, 0);
    let log = world.gh_log();
    assert!(log.contains("repo: false-systems/sykli"), "{log}");
    let mut pr_calls = 0;
    let mut api_calls = 0;
    for line in log.lines().filter(|line| line.starts_with("call ")) {
        if line.contains(" pr ") {
            pr_calls += 1;
            assert!(
                line.contains("--repo false-systems/sykli"),
                "pr call not pinned: {line}"
            );
        }
        if line.contains(" api ") {
            api_calls += 1;
            assert!(!line.contains("--repo"), "api call carries --repo: {line}");
            assert!(
                line.contains("api repos/false-systems/sykli/"),
                "api call not built from the pinned slug: {line}"
            );
        }
    }
    // review --pr calls gh pr at least three times (view, view for the
    // comment, comment), status --pr at least once more (view); both commands
    // read the check runs through gh api.
    assert!(pr_calls >= 4, "{log}");
    assert!(api_calls >= 1, "{log}");
    world.done();
}

#[test]
fn a_pr_that_moves_during_the_review_gets_no_comment() {
    let world = World::new("moved-mid-review");
    // The second gh pr view (the one the comment is rendered from) answers a
    // different head: the review completed for the first head, and no comment
    // may be posted over it.
    let out = world.sykli(
        &["review", "--pr", "332"],
        &[("FAKE_GH_SECOND_HEAD", &world.base())],
    );
    exit(&out, 2);
    let said = text(&out.stderr);
    assert!(said.contains("moved during the review"), "{said}");
    assert!(!world.gh_log().contains("pr comment"), "{}", world.gh_log());
    world.done();
}

use std::path::Path;

/// Capture the contract fixtures from the happy path. Ignored: it writes
/// into the repository, so it runs only on demand
/// (`cargo test --test pr -- --ignored capture_the_fixtures`), when the
/// emitter's output is meant to become the wire example.
#[test]
#[ignore]
fn capture_the_fixtures() {
    let (world, document, comment) = prworld::happy_path("capture");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::write(
        root.join("fixtures/sykli-status-pr.v1.fixture.json"),
        serde_json::to_string_pretty(&document).unwrap() + "\n",
    )
    .unwrap();
    fs::write(
        root.join("fixtures/sykli-verdict-comment.v1.fixture.txt"),
        comment,
    )
    .unwrap();
    world.done();
}
