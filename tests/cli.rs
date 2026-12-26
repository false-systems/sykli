#[path = "support/stdio.rs"]
mod stdio;

use std::{fs, process::Command};

#[test]
fn action_gate_requires_verification_unless_explicitly_disabled() {
    let (_, gate) = include_str!("../action.yml")
        .split_once("    - name: Gate\n")
        .expect("Gate step");
    let (_, script) = gate.split_once("      run: |\n").expect("Gate script");
    for (verify, run, verdict, expected) in [
        ("true", "0", "", 2),
        ("true", "0", "3", 3),
        ("true", "0", "0", 0),
        ("false", "0", "", 0),
        ("false", "1", "", 1),
    ] {
        let out = Command::new("sh")
            .args(["-c", script])
            .env("VERIFY_ENABLED", verify)
            .env("RUN_CODE", run)
            .env("VERIFY_CODE", verdict)
            .output()
            .expect("Gate script runs");
        assert_eq!(
            out.status.code(),
            Some(expected),
            "verify={verify}, run={run}, verdict={verdict}: {out:?}"
        );
    }
}

/// `--version` names the commit the binary was built from, so two builds of
/// one version number can be told apart: `sykli 0.9.0 (a1b2c3d)`, with
/// `, dirty` when the code built differs from that commit, and `, maybe
/// dirty` when git could not say.
#[test]
fn version_names_the_commit_it_was_built_from() {
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .arg("--version")
        .output()
        .expect("binary runs");
    assert!(out.status.success(), "{out:?}");
    let printed = String::from_utf8(out.stdout).unwrap();
    let prefix = format!("sykli {} (", env!("CARGO_PKG_VERSION"));
    let build = printed
        .trim_end()
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| panic!("no commit in {printed:?}"));
    // What the build script says of this checkout, as the test runs where
    // the binary was built.
    let here = build_script::describe(std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    assert_eq!(build, here.commit, "{printed:?}");
}

/// `build.rs`, used as a module to test the commit it names without a build.
#[path = "../build.rs"]
#[allow(dead_code)]
mod build_script;

/// `--version` names the commit of sykli's own repository only. A source
/// tree unpacked inside some other repository is not that repository's
/// commit, nor dirty because that repository does not track it: it is an
/// `unknown commit`, as is one in no repository. A tree that is its own
/// repository's root names its HEAD, `, dirty` once its code differs, and
/// watches HEAD's reflog, which moves on every commit even where the
/// branch's own ref is packed.
#[test]
fn a_build_names_only_its_own_repositorys_commit() {
    let base = std::env::temp_dir().join(format!(
        "sykli-build-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let outer = base.join("outer");
    let package = outer.join("sykli-src");
    fs::create_dir_all(package.join("src")).unwrap();
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=Build Fixture",
                "-c",
                "user.email=build@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };

    // In no repository.
    let build = build_script::describe(&package);
    assert_eq!(build.commit, "unknown commit", "{build:?}");

    // Inside another repository, which even tracks it.
    fs::write(outer.join("outer.txt"), "outer\n").unwrap();
    git(&outer, &["init", "-q", "-b", "main"]);
    fs::write(package.join("Cargo.toml"), "[package]\n").unwrap();
    fs::write(package.join("src/lib.rs"), "\n").unwrap();
    git(&outer, &["add", "-A"]);
    git(&outer, &["commit", "-q", "-m", "outer"]);
    let build = build_script::describe(&package);
    assert_eq!(build.commit, "unknown commit", "{build:?}");
    assert!(build.watched.is_empty(), "{build:?}");

    // Its own repository's root.
    git(&package, &["init", "-q", "-b", "main"]);
    git(&package, &["add", "-A"]);
    git(&package, &["commit", "-q", "-m", "init"]);
    let head = git(&package, &["rev-parse", "--short", "HEAD"]);
    let build = build_script::describe(&package);
    assert_eq!(build.commit, head, "{build:?}");
    // A file outside the code changes nothing; the code does.
    fs::write(package.join("notes.txt"), "x\n").unwrap();
    assert_eq!(build_script::describe(&package).commit, head);
    // An untracked module is code too, whatever the repository's settings
    // would hide.
    git(&package, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(package.join("src/new.rs"), "pub fn f() {}\n").unwrap();
    assert_eq!(
        build_script::describe(&package).commit,
        format!("{head}, dirty")
    );
    fs::remove_file(package.join("src/new.rs")).unwrap();
    assert_eq!(build_script::describe(&package).commit, head);
    // A file git is told not to look at (skip-worktree, assume-unchanged)
    // may hold anything: never said to be clean.
    git(&package, &["update-index", "--skip-worktree", "src/lib.rs"]);
    fs::write(package.join("src/lib.rs"), "// hidden edit\n").unwrap();
    assert_eq!(
        build_script::describe(&package).commit,
        format!("{head}, maybe dirty")
    );
    git(
        &package,
        &["update-index", "--no-skip-worktree", "src/lib.rs"],
    );
    fs::write(package.join("src/lib.rs"), "// edited\n").unwrap();
    assert_eq!(
        build_script::describe(&package).commit,
        format!("{head}, dirty")
    );

    // Whether the code differs cannot be told (git status fails on a
    // corrupt index): never said to be clean.
    let index = package.join(".git/index");
    let kept = fs::read(&index).unwrap();
    fs::write(&index, b"not an index").unwrap();
    assert_eq!(
        build_script::describe(&package).commit,
        format!("{head}, maybe dirty")
    );
    fs::write(&index, kept).unwrap();

    // With the branch's ref packed, HEAD's reflog is what a commit moves.
    git(&package, &["pack-refs", "--all"]);
    let build = build_script::describe(&package);
    assert!(
        build
            .watched
            .iter()
            .any(|path| path.ends_with(".git/logs/HEAD")),
        "{build:?}"
    );
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn help_states_the_identity() {
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .arg("--help")
        .output()
        .expect("binary runs");
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).expect("utf8");
    assert!(text.contains("declared work graphs"));
}

/// Other tools decide what this sykli can do from its help: a flag counts
/// when a line of `<command> --help` lists it (`--flag`, then a space, `<`,
/// `=`, `[` or the end of the line), never when a sentence mentions it. These
/// are the flags they look for; dropping or renaming one turns the ability
/// off for them without an error.
#[test]
fn help_lists_the_flags_other_tools_detect() {
    let facts = ["--repo-root", "--git-common-dir"];
    let mut detected: Vec<(Vec<&str>, Vec<&str>)> = vec![
        (vec!["run"], vec!["--detach", "--json"]),
        (vec!["verify"], vec!["--commit", "--contract", "--json"]),
        (vec!["validate"], vec![]),
        (vec!["lock"], vec![]),
        (vec!["init"], vec!["--contract"]),
        (vec!["hook", "pre-push"], vec!["--contract", "--branch"]),
        (vec!["plan"], vec!["--land", "--json"]),
    ];
    if cfg!(unix) {
        detected.push((
            vec!["status"],
            vec!["--run", "--commit", "--contract", "--json"],
        ));
        detected.push((vec!["approve"], vec!["--remote", "--branch"]));
    }
    for (command, flags) in detected {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(&command)
            .arg("--help")
            .output()
            .unwrap();
        assert!(out.status.success(), "{command:?} --help");
        let help = String::from_utf8(out.stdout).unwrap();
        for flag in flags.iter().chain(&facts) {
            let listed = help.lines().any(|line| {
                line.trim_start().strip_prefix(flag).is_some_and(|rest| {
                    rest.chars()
                        .next()
                        .is_none_or(|next| next.is_whitespace() || "<=[".contains(next))
                })
            });
            assert!(listed, "{command:?} --help lists no {flag}:\n{help}");
        }
    }
}

/// `status --contract` names the contract `--commit` judges by; `--run`
/// reads a run's journal, which records its own contract. Given with
/// `--run`, it was accepted and ignored, so a caller could believe the run
/// was judged by it. It is refused (exit 2) and the refusal names both
/// flags; `verify --contract` without `--commit` still judges the checkout.
#[cfg(unix)]
#[test]
fn status_refuses_a_contract_with_run() {
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["status", "--run", "run_x", "--contract", "other.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("--contract") && said.contains("--run"),
        "{said}"
    );
    assert!(!said.contains("is not a run id"), "{said}");
    let help = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["status", "--help"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&help.stdout).contains("Only with --commit"));
}

#[cfg(unix)]
#[test]
fn executable_mode_invalidates_cache_and_receipt_inputs() {
    use std::os::unix::fs::PermissionsExt;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-mode-{nonce}"));
    fs::create_dir(&root).unwrap();
    // Ignore the input so receipt verification cannot rely on Git's mode tracking.
    fs::write(root.join(".gitignore"), "script\n").unwrap();
    fs::write(root.join("script"), "#!/bin/sh\nexit 0\n").unwrap();
    fs::write(root.join("sykli.json"), r#"{"schema":"sykli-contract.v1","tasks":[{"name":"mode","run":"./script","inputs":["script"]}]}"#).unwrap();
    for args in [
        vec!["init", "--quiet"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=test",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .current_dir(&root)
            .output()
            .unwrap()
    };
    fs::set_permissions(root.join("script"), fs::Permissions::from_mode(0o755)).unwrap();
    let first = run();
    assert!(first.status.success());
    let cached: serde_json::Value = serde_json::from_slice(&run().stdout).unwrap();
    assert_eq!(cached["tasks"][0]["outcome"], "cached");
    assert_eq!(
        explain_json(&root, &[]).1["explanations"][0]["cache"]["status"],
        "available"
    );
    let receipt = root.join(".sykli/mode-receipt.json");
    fs::write(&receipt, first.stdout).unwrap();
    fs::set_permissions(root.join("script"), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        explain_json(&root, &[]).1["explanations"][0]["cache"]["status"],
        "missing"
    );
    let verified = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .arg("verify")
        .arg(&receipt)
        .args(["--contract", "sykli.json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(verified.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&verified.stdout).contains("mismatch: inputs"));
    let changed = run();
    assert_eq!(changed.status.code(), Some(1));
    let failed: serde_json::Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(failed["tasks"][0]["outcome"], "failed");
    fs::set_permissions(root.join("script"), fs::Permissions::from_mode(0o755)).unwrap();
    let restored = run();
    assert!(restored.status.success());
    let restored: serde_json::Value = serde_json::from_slice(&restored.stdout).unwrap();
    assert_eq!(restored["tasks"][0]["outcome"], "cached");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn validate_reports_invalid_contracts() {
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["validate", "nonexistent.json"])
        .output()
        .expect("binary runs");
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).expect("utf8");
    assert!(err.contains("invalid nonexistent.json"));
}

/// A `land` it cannot read makes the contract invalid, never ignored:
/// `validate` exits 1 and `run` cannot evaluate it (exit 2), each naming it.
#[test]
fn a_land_it_cannot_read_makes_the_contract_invalid() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-land-invalid-{nonce}"));
    fs::create_dir_all(&root).unwrap();
    let contract = root.join("contract.json");
    for (land, said) in [
        (r#"{"person":["docs/"]}"#, r#"land.person pattern "docs/""#),
        (r#"{"person":["src/*.{rs,toml}"]}"#, "`{`"),
        (r#"{"reviews":"off"}"#, "land: unknown field `reviews`"),
        (r#"{"review":"never"}"#, "land: unknown variant `never`"),
        ("[]", "land must be an object"),
    ] {
        fs::write(
            &contract,
            format!(
                r#"{{"schema":"sykli-contract.v1","tasks":[{{"name":"t","run":"true"}}],"land":{land}}}"#
            ),
        )
        .unwrap();
        let sykli = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_sykli"))
                .args(args)
                .arg(&contract)
                .current_dir(&root)
                .output()
                .expect("binary runs")
        };
        let out = sykli(&["validate"]);
        assert_eq!(out.status.code(), Some(1), "{land}: {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(said), "{land}: {err}");
        let out = sykli(&["validate", "--json"]);
        let verdict: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(verdict["valid"], false, "{land}");
        assert!(
            verdict["errors"][0].as_str().unwrap().contains(said),
            "{verdict}"
        );
        let out = sykli(&["run"]);
        assert_eq!(out.status.code(), Some(2), "{land}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(said),
            "{land}: {out:?}"
        );
    }
    fs::write(
        &contract,
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}],"land":{"review":"off","person":["AGENTS.md",".github/**","src/*.rs"]}}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .arg("validate")
        .arg(&contract)
        .output()
        .expect("binary runs");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    fs::remove_dir_all(root).unwrap();
}

/// `plan --land` prints the landing workflow the contract declares, alone:
/// for a person, and as `sykli-land.v1` for tools.
#[test]
fn plan_land_shows_the_declared_landing_workflow() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-plan-land-{nonce}"));
    fs::create_dir_all(&root).unwrap();
    let contract = root.join("sykli.json");
    let plan = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .arg("plan")
            .args(args)
            .current_dir(&root)
            .output()
            .expect("binary runs")
    };
    fs::write(
        &contract,
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}],"land":{"review":"off","person":["AGENTS.md",".github/**"]}}"#,
    )
    .unwrap();
    let out = plan(&["--land", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let shown: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        shown,
        serde_json::json!({
            "schema": "sykli-land.v1",
            "contract": "sykli.json",
            "declared": true,
            "review": "off",
            "person": ["AGENTS.md", ".github/**"],
        })
    );
    let out = plan(&["--land"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let said = String::from_utf8_lossy(&out.stdout);
    for word in [
        "sykli run",
        "no review",
        "sykli approve",
        "AGENTS.md",
        ".github/**",
        "what land means",
    ] {
        assert!(said.contains(word), "{word}: {said}");
    }
    assert!(!said.contains("sykli review"), "{said}");

    fs::write(
        &contract,
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}]}"#,
    )
    .unwrap();
    let out = plan(&["--land", "--json", "sykli.json"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let shown: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(shown["declared"], false);
    assert_eq!(shown["review"], "required");
    assert_eq!(shown["person"], serde_json::json!([]));
    let said = String::from_utf8_lossy(&plan(&["--land"]).stdout).into_owned();
    assert!(said.contains("sykli review"), "{said}");
    assert!(said.contains("declares no land"), "{said}");

    let out = plan(&["--land", "--graph"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    fs::remove_dir_all(root).unwrap();
}

/// A receipt says where the run happened, as Rust names the operating
/// system and the processor: a pass on one platform is not a pass on another.
#[test]
fn a_receipt_names_the_platform_it_ran_on() {
    let root = graph_repo(
        "platform",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}]}"#,
    );
    let (code, receipt) = run_json(&root);
    assert_eq!(code, Some(0), "{receipt}");
    assert_eq!(
        receipt["platform"],
        format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH),
        "{receipt}"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn run_json_prints_one_receipt() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-json-{nonce}"));
    fs::create_dir_all(&root).unwrap();
    // Its own repository: a run writes its receipt and journal into the
    // repository it runs in, never the one the tests are built from.
    let init = Command::new("git")
        .args(["init", "--quiet"])
        .arg(&root)
        .output()
        .expect("git runs");
    assert!(init.status.success());
    let commit = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["-c", "user.email=t@t", "-c", "user.name=t"])
        .args(["commit", "--quiet", "--allow-empty", "-m", "empty"])
        .output()
        .expect("git runs");
    assert!(commit.status.success());
    let contract = root.join("contract.json");
    let output = format!("task-output-{nonce}");
    fs::write(&contract, format!(
        r#"{{"schema":"sykli-contract.v1","tasks":[{{"name":"hello","run":"test -z \"$SYKLI_TEST_SECRET\" && test \"$DECLARED\" = visible && printf {output}","env":{{"DECLARED":"visible"}}}}]}}"#
    ))
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "--json"])
        .arg(&contract)
        .current_dir(&root)
        .env("SYKLI_TEST_SECRET", "must-not-leak")
        .output()
        .expect("binary runs");
    fs::remove_dir_all(root).unwrap();

    assert!(out.status.success());
    let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).expect("one JSON value");
    assert_eq!(receipt["schema"], "sykli-receipt.v1");
    assert_eq!(receipt["tasks"][0]["name"], "hello");
    assert_eq!(receipt["tasks"][0]["stdout_truncated"], false);
    assert!(String::from_utf8(out.stderr).unwrap().contains(&output));
}

#[test]
fn verify_accepts_fresh_receipts_and_rejects_stale_trees() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-verify-{nonce}"));
    fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["-c", "user.email=t@t", "-c", "user.name=t"])
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?} failed");
    };
    git(&["init", "--quiet"]);
    fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(root.join("tracked.txt"), "one").unwrap();
    fs::write(root.join("ignored.txt"), "one").unwrap();
    let contract_text = r#"{"schema":"sykli-contract.v1","tasks":[{"name":"noop","run":"true","inputs":["ignored.txt"]}]}"#;
    fs::write(root.join("contract.json"), contract_text).unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["lock", "contract.json"])
        .current_dir(&root)
        .output()
        .expect("binary runs");
    assert!(lock.status.success());
    git(&["add", "--all"]);
    git(&["commit", "--quiet", "-m", "init"]);

    let run = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "contract.json", "--json"])
        .current_dir(&root)
        .output()
        .expect("binary runs");
    assert!(run.status.success());
    // The receipt lives outside the repo so it cannot perturb the tree it
    // describes; in-repo state written by the run (.sykli) is excluded by run.
    let receipt = std::env::temp_dir().join(format!("sykli-verify-{nonce}.receipt.json"));
    fs::write(&receipt, &run.stdout).unwrap();

    let verify = |root: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .arg("verify")
            .arg(&receipt)
            .args(["--contract", "contract.json"])
            .current_dir(root)
            .output()
            .expect("binary runs")
    };
    let fresh = verify(&root);
    assert!(
        fresh.status.success(),
        "fresh verify failed: {}",
        String::from_utf8_lossy(&fresh.stdout)
    );
    assert!(String::from_utf8_lossy(&fresh.stdout).contains("verified"));

    // Ignored declared inputs are still part of the execution identity.
    fs::write(root.join("ignored.txt"), "two").unwrap();
    let stale_input = verify(&root);
    assert_eq!(stale_input.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&stale_input.stdout).contains("mismatch: inputs"));
    fs::write(root.join("ignored.txt"), "one").unwrap();

    // A stale tree or contract drift is a refusal (3), and a
    // bad or incomplete outcome is 1.
    fs::write(root.join("tracked.txt"), "two").unwrap();
    let stale = verify(&root);
    assert_eq!(stale.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&stale.stdout).contains("mismatch: tree"));
    fs::write(root.join("tracked.txt"), "one").unwrap();

    fs::write(
        root.join("contract.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"noop","run":"false","inputs":["ignored.txt"]}]}"#,
    )
    .unwrap();
    assert_eq!(verify(&root).status.code(), Some(3));
    fs::write(root.join("contract.json"), contract_text).unwrap();

    let receipt_bytes = fs::read(&receipt).unwrap();
    let mut incomplete: serde_json::Value = serde_json::from_slice(&receipt_bytes).unwrap();
    incomplete.as_object_mut().unwrap().remove("tasks");
    fs::write(&receipt, serde_json::to_vec(&incomplete).unwrap()).unwrap();
    assert_eq!(verify(&root).status.code(), Some(2));

    let mut failed: serde_json::Value = serde_json::from_slice(&receipt_bytes).unwrap();
    failed["tasks"][0]["importable"] = false.into();
    fs::write(&receipt, serde_json::to_vec(&failed).unwrap()).unwrap();
    assert_eq!(verify(&root).status.code(), Some(1));

    // An honest failed record (outcome, exit code and error agree) is exit 1;
    // an outcome that disagrees with its own records is not a receipt (exit 2).
    failed["tasks"][0]["importable"] = true.into();
    failed["outcome"] = "failed".into();
    fs::write(&receipt, serde_json::to_vec(&failed).unwrap()).unwrap();
    assert_eq!(verify(&root).status.code(), Some(2));
    failed["tasks"][0]["outcome"] = "failed".into();
    failed["tasks"][0]["exit_code"] = 1.into();
    failed["tasks"][0]["error"] = "exit status: 1".into();
    fs::write(&receipt, serde_json::to_vec(&failed).unwrap()).unwrap();
    assert_eq!(verify(&root).status.code(), Some(1));

    fs::remove_file(receipt).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn plan_json_identifies_the_graph_and_affected_tasks() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-plan-{nonce}"));
    fs::create_dir_all(&root).unwrap();
    let input = root.join("input.txt");
    fs::write(&input, "changed").unwrap();
    let contract = root.join("contract.json");
    fs::write(
        &contract,
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"build","run":"true","inputs":["input.txt"]},{"name":"test","run":"true","after":["build"]}]}"#,
    )
    .unwrap();

    // Contract paths are repository-relative, so the tree under test is named
    // by the working directory rather than by an absolute workdir the contract
    // declares. `absolute` resolves `input.txt` against the same directory.
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .current_dir(&root)
        .args(["plan", "--json", "contract.json", "--changed", "input.txt"])
        .output()
        .expect("binary runs");
    fs::remove_dir_all(root).unwrap();

    assert!(out.status.success());
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["schema"], "sykli-plan.v1");
    assert_eq!(plan["contract_hash"].as_str().unwrap().len(), 64);
    assert_eq!(plan["tasks"], serde_json::json!(["build", "test"]));
    assert_eq!(plan.as_object().unwrap().len(), 3);
}

#[test]
fn plan_graph_labels_declared_relationships_without_running_tasks() {
    let root = std::env::temp_dir().join(format!("sykli-plan-graph-{}", std::process::id()));
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"smoke","run":"touch ran","after":["build","lint"]},
            {"name":"build","run":"touch ran","workdir":"app","inputs":["src.txt"],"outputs":["bin"]},
            {"name":"lint","run":"touch ran"}
        ]}"#,
    )
    .unwrap();
    let plan = |json| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sykli"));
        command
            .current_dir(&root)
            .args(["plan", "--graph", "--changed", "app/src.txt"]);
        if json {
            command.arg("--json");
        }
        command.output().expect("binary runs")
    };
    let json = plan(true);
    let text = plan(false);
    let wrote =
        root.join("ran").exists() || root.join("app/ran").exists() || root.join(".sykli").exists();
    fs::remove_dir_all(&root).unwrap();
    assert!(!wrote, "planning must not execute tasks or write run state");
    assert!(json.status.success(), "{json:?}");
    let plan: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(plan["tasks"], serde_json::json!(["build", "smoke"]));
    assert_eq!(
        plan["graph"],
        serde_json::json!([
            {"task":"build","selected":true,"workdir":"app","relationships":[
                {"kind":"reads","path":"src.txt"},{"kind":"writes","path":"bin"}
            ]},
            {"task":"lint","selected":false,"workdir":".","relationships":[]},
            {"task":"smoke","selected":true,"workdir":".","relationships":[
                {"kind":"requires","task":"build"},{"kind":"requires","task":"lint"}
            ]}
        ])
    );
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("lint (not selected)"), "{text}");
    assert!(text.contains("requires lint to pass"), "{text}");
}

#[test]
fn graph_defaults_to_json_even_when_an_emitter_is_present() {
    let root = graph_repo(
        "graph-json",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"json-task","run":"true"}]}"#,
    );
    fs::write(root.join("sykli.rs"), "not a Rust emitter").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--graph", "--json"])
        .current_dir(&root)
        .output()
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(out.status.success(), "{out:?}");
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["graph"][0]["task"], "json-task");
}

#[test]
fn graph_rejects_an_explicit_emitter_and_does_not_fall_back_to_it() {
    let root = graph_repo(
        "graph-no-emitter",
        r#"{"schema":"sykli-contract.v1","tasks":[]}"#,
    );
    fs::remove_file(root.join("sykli.json")).unwrap();
    fs::write(root.join("sykli.rs"), "not a Rust emitter").unwrap();
    let plan = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["plan", "--graph"])
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let explicit = plan(&["sykli.rs"]);
    let implicit = plan(&[]);
    let wrote = root.join("sykli.json").exists() || root.join(".sykli").exists();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(explicit.status.code(), Some(2), "{explicit:?}");
    assert!(
        String::from_utf8_lossy(&explicit.stderr).contains("--graph reads JSON contracts only"),
        "{explicit:?}"
    );
    assert_eq!(implicit.status.code(), Some(2), "{implicit:?}");
    assert!(
        String::from_utf8_lossy(&implicit.stderr).contains("use sykli init"),
        "{implicit:?}"
    );
    assert!(
        !wrote,
        "neither invocation may write a contract or run state"
    );
}

#[test]
fn plan_json_without_changed_selects_the_whole_graph() {
    let contract = std::env::temp_dir().join(format!("sykli-plan-all-{}.json", std::process::id()));
    fs::write(
        &contract,
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"build","run":"true"},{"name":"test","run":"true","after":["build"]}]}"#,
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--json"])
        .arg(&contract)
        .output()
        .expect("binary runs");
    fs::remove_file(&contract).unwrap();

    assert!(out.status.success());
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["tasks"], serde_json::json!(["build", "test"]));
}

#[test]
fn a_json_contract_is_the_default_when_there_is_no_emitter() {
    // `sykli init` writes sykli.json and no sykli.rs; every command must then
    // work without naming the contract, as the README shows.
    let dir = std::env::temp_dir().join(format!(
        "sykli-default-json-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}]}"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sykli"))
        .current_dir(&dir)
        .args(["validate", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(verdict["schema"], "sykli-validate.v1");
    assert_eq!(verdict["contract"], "sykli.json");
    assert_eq!(verdict["valid"], true);
    assert_eq!(verdict["contract_hash"].as_str().map(str::len), Some(64));
    // An explicit path is never rewritten.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sykli"))
        .current_dir(&dir)
        .args(["validate", "missing.json", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    // An invalid contract is a verdict too, with its errors, and exits 1.
    std::fs::write(
        dir.join("bad.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"a","run":"true","after":["missing"]}]}"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sykli"))
        .current_dir(&dir)
        .args(["validate", "bad.json", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(verdict["schema"], "sykli-validate.v1");
    assert_eq!(verdict["valid"], false);
    assert!(verdict["contract_hash"].is_null());
    assert!(
        verdict["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty()),
        "{verdict}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A git repository with one committed contract, ready for `sykli run`.
fn graph_repo(name: &str, contract: &str) -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-{name}-{nonce}"));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("sykli.json"), contract).unwrap();
    for args in [
        vec!["init", "--quiet"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    root
}

#[test]
fn an_unreadable_plan_explains_its_error_as_json() {
    for contract in ["absent.json", "other.rs"] {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["plan", contract, "--explain", "--json"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(error["code"], 2);
        assert!(error["message"].as_str().unwrap().contains("JSON"));
    }
}

#[cfg(unix)]
#[test]
fn selected_run_never_proves_the_commit() {
    let root = graph_repo(
        "selected",
        r#"{"schema":"sykli-contract.v1","tasks":[
        {"name":"setup","run":"true"},
        {"name":"test","run":"true","inputs":["sykli.json"],"after":["setup"]},
        {"name":"unrelated","run":"exit 7","after":["setup"]}
    ]}"#,
    );
    let invoke = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .arg("--json")
            .current_dir(&root)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let receipt = invoke(&["run", "--changed", "sykli.json"], 4);
    assert_eq!(receipt["outcome"], "partial");
    assert_eq!(receipt["selected"], serde_json::json!(["setup", "test"]));
    assert_eq!(receipt["tasks"].as_array().unwrap().len(), 2);
    let verify = |value: &serde_json::Value, code| {
        fs::write(root.join(".sykli/sample"), value.to_string()).unwrap();
        invoke(&["verify", ".sykli/sample", "--commit", "HEAD"], code)
    };
    let checked = verify(&receipt, 4);
    assert_eq!(checked["verified"], false);
    assert_eq!(checked["stage"], "selection");
    assert_eq!(invoke(&["verify", ".sykli/sample"], 4)["verified"], false);
    assert_eq!(
        invoke(&["status", "--commit", "HEAD"], 0)["verdict"],
        "partial"
    );
    let mut invalid = receipt.clone();
    invalid["outcome"] = "passed".into();
    assert_eq!(verify(&invalid, 2)["verified"], false);
    let empty = invoke(&["run", "--changed", "unused"], 4);
    assert_eq!(empty["selected"], serde_json::json!([]));
    assert_eq!(verify(&empty, 4)["verified"], false);
    assert_eq!(invoke(&["run"], 1)["outcome"], "failed");
    assert_eq!(
        invoke(&["status", "--commit", "HEAD"], 0)["verdict"],
        "failed"
    );
    fs::remove_dir_all(root).unwrap();
}

fn run_json(root: &std::path::Path) -> (Option<i32>, serde_json::Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "sykli.json", "--json"])
        .current_dir(root)
        .output()
        .unwrap();
    let receipt = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.code(), receipt)
}

/// A task that declares `"reuse": false` runs on every run, whatever the
/// cache holds, as a deployment must, and its receipt entry says so; the task
/// before it is reused as ever. No pass of it is stored for a later run to
/// find, and a receipt that says it was reused contradicts its contract.
#[test]
fn a_task_that_forbids_reuse_runs_every_time_and_says_so() {
    let root = graph_repo(
        "no-reuse",
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"check","run":"true"},
            {"name":"ship","run":"mkdir -p .sykli && echo shipped >> .sykli/shipped.log","after":["check"],"reuse":false}]}"#,
    );
    let task = |receipt: &serde_json::Value, name: &str| {
        receipt["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no task {name} in {receipt}"))
    };
    let (code, first) = run_json(&root);
    assert_eq!(code, Some(0), "{first}");
    assert_eq!(task(&first, "ship")["outcome"], "passed");
    let (code, second) = run_json(&root);
    assert_eq!(code, Some(0), "{second}");
    assert_eq!(task(&second, "check")["outcome"], "cached");
    assert_eq!(task(&second, "ship")["outcome"], "passed", "{second}");
    assert_eq!(task(&second, "ship")["reuse"], false);
    assert!(task(&second, "check").get("reuse").is_none(), "{second}");
    assert_eq!(
        fs::read_to_string(root.join(".sykli/shipped.log")).unwrap(),
        "shipped\nshipped\n"
    );
    let (_, plan) = explain_json(&root, &[]);
    let cache = |name: &str| {
        plan["explanations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|explained| explained["task"] == name)
            .map(|explained| explained["cache"]["status"].clone())
            .unwrap()
    };
    assert_eq!(cache("check"), "available");
    assert_eq!(cache("ship"), "missing", "{plan}");

    let verify = |receipt: &serde_json::Value| {
        let path = root.join(".sykli/edited-receipt.json");
        fs::write(&path, receipt.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .arg("verify")
            .arg(&path)
            .args(["--contract", "sykli.json"])
            .current_dir(&root)
            .output()
            .unwrap()
    };
    assert_eq!(verify(&second).status.code(), Some(0));
    let mut reused = second.clone();
    for record in reused["tasks"].as_array_mut().unwrap() {
        if record["name"] == "ship" {
            record["outcome"] = "cached".into();
            record["exit_code"] = serde_json::Value::Null;
        }
    }
    let out = verify(&reused);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("reuse"), "{said}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_downstream_task_is_not_cached_against_outputs_it_never_saw() {
    let root = graph_repo(
        "after",
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"a","run":"cp seed a.txt","inputs":["seed"],"outputs":["a.txt"]},
            {"name":"b","run":"cat a.txt","after":["a"]}]}"#,
    );
    fs::write(root.join("seed"), "v1").unwrap();
    fs::write(root.join(".gitignore"), "a.txt\n").unwrap();
    let (code, first) = run_json(&root);
    assert_eq!(code, Some(0));
    assert_eq!(first["tasks"][1]["stdout"], "v1");
    let (_, second) = run_json(&root);
    assert_eq!(second["tasks"][1]["outcome"], "cached");
    fs::write(root.join("seed"), "v2").unwrap();
    let (code, third) = run_json(&root);
    assert_eq!(code, Some(0));
    assert_eq!(third["tasks"][0]["outcome"], "passed", "upstream re-ran");
    assert_eq!(
        third["tasks"][1]["outcome"], "passed",
        "downstream must not be served from cache"
    );
    assert_eq!(third["tasks"][1]["stdout"], "v2");
    fs::remove_dir_all(root).unwrap();
}

/// Copy a directory tree, as `cp -R` would. Only the S2 test below uses it,
/// and that test is Unix-only.
#[cfg(unix)]
fn copy_dir(source: &std::path::Path, target: &std::path::Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let to = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), &to).unwrap();
        }
    }
}

/// WP-00 finding S2, desired behavior ratified as D-06 and implemented in
/// WP-05 (was expected red before it): a cache entry restored under a key it
/// was not stored for must never pass. Before D-06, `provenance_valid`
/// checked the entry's receipt and output digests but never bound the entry
/// to the key directory it was read from, so copying the cache directory of
/// a run with input A over the key of a run with input B let the B run
/// restore A's output as `cached` and exit 0. Now the key binds the complete
/// input snapshot and the evaluator version, and the entry records the key
/// and evaluator it was stored under, so under input B the entry MISSES and
/// the task RERUNS SUCCESSFULLY — exit 0, outcome `passed`, input B's
/// output. A nonzero exit, a panic, or any crash is not accepted as a
/// substitute.
#[cfg(unix)]
#[test]
fn wp00_s2_a_cache_entry_copied_to_another_inputs_key_must_not_restore() {
    let root = graph_repo(
        "wp00-s2-wrong-key",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"cp","run":"cp input.txt output.txt","inputs":["input.txt"],"outputs":["output.txt"]}]}"#,
    );
    fs::write(root.join(".gitignore"), "output.txt\n").unwrap();
    let cache = root.join(".sykli/cache");
    let keys = || {
        let mut keys = fs::read_dir(&cache)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        keys.sort();
        keys
    };
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .current_dir(&root)
            .output()
            .unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code(), receipt)
    };
    // Input A runs and is cached under its own key.
    fs::write(root.join("input.txt"), "A\n").unwrap();
    let (code, first) = run();
    assert_eq!(code, Some(0), "{first}");
    assert_eq!(first["tasks"][0]["outcome"], "passed", "{first}");
    let after_first = keys();
    assert_eq!(after_first.len(), 1, "one cache entry after the first run");
    let key_a = after_first[0].clone();
    // Input B is a different key and re-runs.
    fs::write(root.join("input.txt"), "B\n").unwrap();
    let (code, second) = run();
    assert_eq!(code, Some(0), "{second}");
    assert_eq!(second["tasks"][0]["outcome"], "passed", "{second}");
    let key_b = keys()
        .into_iter()
        .find(|key| key != &key_a)
        .expect("a second key for input B");
    // Copy A's entry over B's key, as the reproduction does.
    fs::remove_dir_all(cache.join(&key_b)).unwrap();
    copy_dir(&cache.join(&key_a), &cache.join(&key_b));
    fs::remove_file(root.join("output.txt")).unwrap();
    // D-06 behavior: the entry under B's key must MISS and the task must
    // RERUN SUCCESSFULLY — exit 0, outcome "passed", input B's output. A
    // nonzero exit, a panic, or any crash is not accepted as a substitute.
    let (code, third) = run();
    let outcome = third["tasks"][0]["outcome"].as_str().unwrap_or("?");
    let output = fs::read_to_string(root.join("output.txt")).unwrap_or_default();
    assert!(
        code == Some(0) && outcome == "passed" && output == "B\n",
        "WP-00 S2: input B must miss the cache and rerun successfully \
         (exit 0, outcome passed, output B); got exit {code:?}, outcome {outcome:?}, \
         output {output:?}: {third}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn tasks_get_no_stdin_and_dash_commands_are_commands() {
    let root = graph_repo(
        "stdin",
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"reads","run":"cat; echo done"},
            {"name":"dash","run":"-n 2>/dev/null || echo ran-as-command"}]}"#,
    );
    let out = stdio::output(
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .current_dir(&root),
        b"secret input\n",
    )
    .unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(receipt["tasks"][0]["outcome"], "passed");
    assert_eq!(
        receipt["tasks"][0]["stdout"], "done\n",
        "stdin must be empty for tasks"
    );
    assert_eq!(receipt["tasks"][1]["outcome"], "passed");
    assert!(
        receipt["tasks"][1]["stdout"]
            .as_str()
            .unwrap()
            .contains("ran-as-command")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn run_and_plan_exit_2_when_they_cannot_evaluate() {
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "missing.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "missing.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let root = graph_repo(
        "notes",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}]}"#,
    );
    fs::write(root.join("notes.txt"), "not a contract").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "notes.txt"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("neither a .json contract nor a .rs emitter")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_clean_checkout_is_not_dirty_when_tracked_files_are_ignored_or_under_sykli() {
    let root = graph_repo(
        "dirty",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}]}"#,
    );
    fs::write(root.join("gen.txt"), "generated").unwrap();
    fs::write(root.join(".gitignore"), "gen.txt\n").unwrap();
    fs::create_dir_all(root.join(".sykli/evidence")).unwrap();
    fs::write(root.join(".sykli/evidence/bundle.json"), "{}").unwrap();
    for args in [
        vec![
            "add",
            "-f",
            "gen.txt",
            ".gitignore",
            ".sykli/evidence/bundle.json",
        ],
        vec![
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "-m",
            "tracked",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let (code, receipt) = run_json(&root);
    assert_eq!(code, Some(0));
    assert_eq!(receipt["subject"]["dirty"], false, "{}", receipt["subject"]);
    fs::write(root.join("gen.txt"), "changed").unwrap();
    let (_, receipt) = run_json(&root);
    assert_eq!(
        receipt["subject"]["dirty"], true,
        "a modified tracked file is dirty even if ignored"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_truncated_capture_still_verifies() {
    let root = graph_repo(
        "truncate",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"loud","run":"head -c 1200000 /dev/zero | tr '\\0' x"}]}"#,
    );
    let (code, receipt) = run_json(&root);
    assert_eq!(code, Some(0));
    assert_eq!(receipt["tasks"][0]["stdout_truncated"], true);
    assert_eq!(receipt["tasks"][0]["importable"], true);
    let path = root.join("receipt.json");
    fs::write(&path, receipt.to_string()).unwrap();
    // The receipt lives outside the tree it describes.
    let outside = std::env::temp_dir().join(format!("sykli-receipt-{}.json", std::process::id()));
    fs::rename(&path, &outside).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .arg("verify")
        .arg(&outside)
        .args(["--contract", "sykli.json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = fs::remove_file(outside);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn inherited_variables_reach_the_task_but_only_their_digests_reach_the_receipt() {
    let root = graph_repo(
        "inherit",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"show","run":"printf %s \"$SYKLI_INHERIT_TEST\"","inherit":["SYKLI_INHERIT_TEST","SYKLI_UNSET_TEST"]}]}"#,
    );
    let run = |value: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .env("SYKLI_INHERIT_TEST", value)
            .env_remove("SYKLI_UNSET_TEST")
            .current_dir(&root)
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let first = run("alpha");
    assert_eq!(first["tasks"][0]["stdout"], "alpha");
    // The old field, a plain SHA-256, is no longer written.
    assert!(first["tasks"][0]["inherited_digests"].is_null(), "{first}");
    let digests = &first["tasks"][0]["inherited_keyed_digests"];
    assert_eq!(digests["SYKLI_UNSET_TEST"], "absent");
    let digest = digests["SYKLI_INHERIT_TEST"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    assert!(
        !first.to_string().contains("alpha\"") || first["tasks"][0]["stdout"] == "alpha",
        "value appears only as task output"
    );
    assert!(
        !digests.to_string().contains("alpha"),
        "receipt records the digest, never the value"
    );
    let cached = run("alpha");
    assert_eq!(cached["tasks"][0]["outcome"], "cached");
    assert_eq!(cached["tasks"][0]["inherited_keyed_digests"], *digests);
    let changed = run("beta");
    assert_eq!(
        changed["tasks"][0]["outcome"], "passed",
        "a different inherited value is a different task"
    );
    assert_eq!(changed["tasks"][0]["stdout"], "beta");
    // A name cannot be both declared and inherited.
    fs::write(
        root.join("bad.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"x","run":"true","env":{"A":"1"},"inherit":["A"]}]}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["validate", "bad.json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("inherits"));
    fs::remove_dir_all(root).unwrap();
}

/// An inherited value's digest in a receipt was its plain SHA-256, and CI
/// uploads receipts: a short token could be found from it by trying every
/// candidate. The digest is now keyed by a secret of the clone's own, which
/// no receipt holds, so a receipt carries nothing a guess can be checked
/// against. It is the same on every run of one clone (the cache still hits
/// for the same value and misses for another), and another clone, with its
/// own key, digests the same value differently. A contract that inherits
/// nothing makes no key.
#[test]
fn an_inherited_value_leaves_no_guessable_digest_in_a_receipt() {
    use sha2::{Digest, Sha256};
    let contract = r#"{"schema":"sykli-contract.v1","tasks":[{"name":"use","run":"test -n \"$SYKLI_TOKEN_TEST\"","inherit":["SYKLI_TOKEN_TEST"]}]}"#;
    let root = graph_repo("inherit-key", contract);
    let key = root.join(".git/sykli/inherit-key");
    let run = |root: &std::path::Path, value: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .env("SYKLI_TOKEN_TEST", value)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let plain = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
    let explain = |root: &std::path::Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["plan", "--explain", "--json"])
            .env("SYKLI_TOKEN_TEST", "1234")
            .current_dir(root)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        plan["explanations"][0]["cache"]["status"].clone()
    };

    // plan --explain only reads: before any run there is no key, so nothing
    // can be cached under it, and it makes none.
    assert_eq!(explain(&root), "missing");
    assert!(!key.exists(), "plan --explain made the key");
    let first = run(&root, "1234");
    assert!(first["tasks"][0]["inherited_digests"].is_null(), "{first}");
    assert_eq!(explain(&root), "available");
    let digest = first["tasks"][0]["inherited_keyed_digests"]["SYKLI_TOKEN_TEST"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(digest.len(), 64);
    let receipt = first.to_string();
    for guess in ["1234", "SYKLI_TOKEN_TEST=1234", "SYKLI_TOKEN_TEST\u{0}1234"] {
        assert!(!receipt.contains(&plain(guess)), "{guess}: {receipt}");
    }
    assert!(key.is_file(), "the key is kept in the common git directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&key).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the key is its owner's alone");
    }
    assert!(!receipt.contains(fs::read_to_string(&key).unwrap().trim()));

    let again = run(&root, "1234");
    assert_eq!(again["tasks"][0]["outcome"], "cached");
    assert_eq!(
        again["tasks"][0]["inherited_keyed_digests"]["SYKLI_TOKEN_TEST"],
        digest.as_str()
    );
    let changed = run(&root, "1235");
    assert_eq!(changed["tasks"][0]["outcome"], "passed");
    assert_ne!(
        changed["tasks"][0]["inherited_keyed_digests"]["SYKLI_TOKEN_TEST"],
        digest.as_str()
    );

    let clone = root.with_extension("clone");
    let cloned = Command::new("git")
        .args(["clone", "--quiet"])
        .arg(&root)
        .arg(&clone)
        .output()
        .unwrap();
    assert!(cloned.status.success());
    let other = run(&clone, "1234");
    assert_ne!(
        other["tasks"][0]["inherited_keyed_digests"]["SYKLI_TOKEN_TEST"],
        digest.as_str(),
        "another clone has its own key"
    );

    // Nothing inherited, no key.
    let plain_root = graph_repo(
        "no-inherit-key",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}]}"#,
    );
    run(&plain_root, "1234");
    assert!(!plain_root.join(".git/sykli/inherit-key").exists());
    for directory in [root, clone, plain_root] {
        fs::remove_dir_all(directory).unwrap();
    }
}

/// sykli#64: a Cargo graph runs on whatever compiler rustup resolves. Moving
/// rustup's default changes neither the shell, `PATH` nor any declared input,
/// so without the toolchain in the key a pass recorded under one rustc was
/// reused under another. A fake `rustc` and `cargo` on one fixed `PATH` entry
/// stand in for rustup's proxies: only what they report changes.
#[cfg(unix)]
#[test]
fn a_cargo_graph_is_not_reused_across_a_toolchain_change() {
    use std::os::unix::fs::PermissionsExt;
    let root = graph_repo(
        "toolchain",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"check","run":"cargo check","inputs":["Cargo.toml"]},{"name":"probe","run":"rustc -vV","inputs":["probe.txt"]}]}"#,
    );
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"t\"\n").unwrap();
    fs::write(root.join("probe.txt"), "probe").unwrap();
    let bin = root.with_extension("bin");
    fs::create_dir(&bin).unwrap();
    let toolchain = |version: &str| {
        for (tool, line) in [("rustc", "rustc"), ("cargo", "cargo")] {
            let path = bin.join(tool);
            fs::write(&path, format!("#!/bin/sh\necho '{line} {version}'\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .env("PATH", &path)
            .current_dir(&root)
            .output()
            .unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        receipt["tasks"][0]["outcome"].as_str().unwrap().to_string()
    };
    let explain = || {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["plan", "--explain", "--json"])
            .env("PATH", &path)
            .current_dir(&root)
            .output()
            .unwrap();
        let plan: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        plan["explanations"][0]["cache"]["status"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let selected = || {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--changed", "probe.txt", "--json"])
            .env("PATH", &path)
            .current_dir(&root)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(4),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(receipt["tasks"][0]["name"], "probe");
        receipt["tasks"][0]["outcome"].clone()
    };
    toolchain("1.89.0");
    assert_eq!(run(), "passed");
    assert_eq!(run(), "cached");
    assert_eq!(explain(), "available");
    assert_eq!(selected(), "cached", "the full gate already ran this task");
    toolchain("1.98.1");
    assert_eq!(
        selected(),
        "passed",
        "the selected graph still binds the compiler"
    );
    assert_eq!(
        explain(),
        "missing",
        "explain and run agree that another compiler has no cached pass"
    );
    assert_eq!(run(), "passed", "a different compiler is a different task");
    assert_eq!(run(), "cached");
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(bin).unwrap();
}

/// WP-00 finding S3, desired behavior ratified as D-06 and implemented in
/// WP-05 (was expected red before it): when the compiler a task actually
/// resolves through its own declared `env` changes, the task must rerun, not
/// be served from cache. Before D-06 the toolchain probe (`graph_runtime`)
/// resolved `rustc -vV && cargo -V` with only the runtime's inherited
/// environment, while the task launch adds the task's declared environment
/// on top, so a fake `rustc` earlier on the task-declared `PATH` was
/// invisible to the fingerprint: changing it from 1.0.0-fake to 2.0.0-fake
/// left the second run `cached` with the task never re-run. Now the
/// fingerprint also folds what each distinct task environment resolves the
/// tools to. The probe's own toolchain here stands on the process `PATH`
/// and stays constant, which is what makes the gap visible. D-06 behavior:
/// the changed compiler must MISS and the task RERUN SUCCESSFULLY — exit 0,
/// outcome `passed`, two task calls. A nonzero exit, a panic, or any crash
/// is not accepted as a substitute.
#[cfg(unix)]
#[test]
fn wp00_s3_a_compiler_change_on_the_tasks_declared_path_must_rerun_or_fail() {
    use std::os::unix::fs::PermissionsExt;
    let root = graph_repo(
        "wp00-s3-task-path",
        r#"{"schema":"sykli-contract.v1","tasks":[]}"#,
    );
    let base = root.with_extension("wp00s3");
    let probe_bin = base.join("probe-bin");
    let task_bin = base.join("task-bin");
    fs::create_dir_all(&probe_bin).unwrap();
    fs::create_dir_all(&task_bin).unwrap();
    // The toolchain the probe resolves, on the process PATH: constant.
    for (tool, line) in [
        ("rustc", "rustc 9.9.9-probe"),
        ("cargo", "cargo 9.9.9-probe"),
    ] {
        let path = probe_bin.join(tool);
        fs::write(&path, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The compiler the task actually resolves, earlier on its declared PATH.
    let task_rustc = |version: &str| {
        let path = task_bin.join("rustc");
        fs::write(&path, format!("#!/bin/sh\necho 'rustc {version}'\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"t\"\n").unwrap();
    let calls = base.join("task.calls");
    fs::write(
        root.join("sykli.json"),
        format!(
            r#"{{"schema":"sykli-contract.v1","tasks":[{{"name":"build","run":"echo run >> '{}'; rustc -vV","inputs":["Cargo.toml"],"env":{{"PATH":"{}:/usr/bin:/bin"}}}}]}}"#,
            calls.display(),
            task_bin.display()
        ),
    )
    .unwrap();
    let path = format!("{}:{}", probe_bin.display(), std::env::var("PATH").unwrap());
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .env("PATH", &path)
            .current_dir(&root)
            .output()
            .unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code(), receipt)
    };
    let task_calls = || {
        fs::read_to_string(&calls)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    };
    task_rustc("1.0.0-fake");
    let (code, first) = run();
    assert_eq!(code, Some(0), "{first}");
    assert_eq!(first["tasks"][0]["outcome"], "passed", "{first}");
    assert_eq!(task_calls(), 1, "the task ran once");
    // The compiler the task resolves changes; nothing the key covered before
    // D-06 does.
    // D-06 behavior: the entry must MISS and the task RERUN SUCCESSFULLY —
    // exit 0, outcome "passed", two task calls; nonzero is no substitute.
    task_rustc("2.0.0-fake");
    let (code, second) = run();
    let outcome = second["tasks"][0]["outcome"].as_str().unwrap_or("?");
    let calls = task_calls();
    assert!(
        code == Some(0) && outcome == "passed" && calls == 2,
        "WP-00 S3: the compiler change from 1.0.0-fake to 2.0.0-fake must miss the cache \
         and rerun successfully (exit 0, outcome passed, task calls 2); got exit {code:?}, \
         outcome {outcome:?}, task calls {calls}: {second}"
    );
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(base).unwrap();
}

/// D-06 known limitation, recorded for owner review (not ratified as desired
/// behavior): the cache key binds what a tool *reports*, not its binary
/// identity. Two different compiler binaries with identical `-vV` output
/// produce identical probe reports, hence one fingerprint and one key, so a
/// pass recorded under one is served under the other — here binary Y would
/// have printed `payload-Y`, but run B restores binary X's `payload-X` as
/// `cached`. This test pins what the code does end to end and chooses no final
/// semantics; binding binary identity is a broader probing rule than D-06
/// ratified. (The vector: the two fakes differ only in what they print for
/// `--payload`, never for `-vV`.)
#[cfg(unix)]
#[test]
#[ignore = "D-06 limitation, owner review: identical tool reports from different binaries share a cached pass"]
fn d06_limitation_identical_tool_reports_from_different_binaries_share_a_pass() {
    use std::os::unix::fs::PermissionsExt;
    let root = graph_repo(
        "d06-identical-reports",
        r#"{"schema":"sykli-contract.v1","tasks":[]}"#,
    );
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"t\"\n").unwrap();
    fs::write(root.join(".gitignore"), "out.txt\n").unwrap();
    let bin = root.with_extension("d06bin");
    fs::create_dir_all(&bin).unwrap();
    // `cargo` is constant; `rustc` is rewritten between the two runs. Both
    // binaries answer `-vV` identically and differ only on `--payload`.
    let cargo = bin.join("cargo");
    fs::write(&cargo, "#!/bin/sh\necho 'cargo 9.9.9'\n").unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let rustc = |payload: &str| {
        let path = bin.join("rustc");
        fs::write(
            &path,
            format!("#!/bin/sh\nif [ \"$1\" = \"-vV\" ]; then echo 'rustc 1.0.0'; else echo 'payload-{payload}'; fi\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"build","run":"rustc --payload > out.txt","inputs":["Cargo.toml"],"outputs":["out.txt"]}]}"#,
    )
    .unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["run", "sykli.json", "--json"])
            .env("PATH", &path)
            .current_dir(&root)
            .output()
            .unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code(), receipt)
    };
    rustc("X");
    let (code, first) = run();
    assert_eq!(code, Some(0), "{first}");
    assert_eq!(first["tasks"][0]["outcome"], "passed", "{first}");
    assert_eq!(
        fs::read_to_string(root.join("out.txt")).unwrap(),
        "payload-X\n"
    );
    // Binary Y reports identically for `-vV`; only its `--payload` differs.
    rustc("Y");
    let (code, second) = run();
    let outcome = second["tasks"][0]["outcome"].as_str().unwrap_or("?");
    let output = fs::read_to_string(root.join("out.txt")).unwrap_or_default();
    // The limitation, pinned: identical reports mean one key, so Y's run is
    // served X's cached output. An owner ratifying binary identity would
    // turn this into a desired-behavior regression (passed + payload-Y).
    assert!(
        code == Some(0) && outcome == "cached" && output == "payload-X\n",
        "limitation vector: expected the identical-report share (cached, payload-X); \
         got exit {code:?}, outcome {outcome:?}, output {output:?}: {second}"
    );
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(bin).unwrap();
}

#[test]
fn an_existing_lock_must_pin_the_named_contract() {
    let root = graph_repo(
        "missing-lock-entry",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"a","run":"echo ran > sentinel"}]}"#,
    );
    let sykli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    assert!(sykli(&["validate", "sykli.json"]).status.success());
    let receipt = sykli(&["run", "sykli.json", "--json"]);
    assert!(receipt.status.success(), "{receipt:?}");
    fs::write(root.join(".sykli/pin-test.json"), receipt.stdout).unwrap();
    fs::remove_file(root.join("sentinel")).unwrap();
    for contracts in [
        serde_json::json!({}),
        serde_json::json!({"other.json": "kept"}),
    ] {
        fs::write(
            root.join("sykli.lock"),
            serde_json::to_vec(&serde_json::json!({
                "schema": "sykli-lock.v2", "contracts": contracts
            }))
            .unwrap(),
        )
        .unwrap();
        for command in ["validate", "plan", "run"] {
            let output = sykli(&[command, "sykli.json"]);
            assert!(!output.status.success(), "{command} accepted a missing pin");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("does not pin sykli.json"),
                "{output:?}"
            );
        }
        assert!(!root.join("sentinel").exists());
        for args in [
            vec!["add", "sykli.lock"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--quiet",
                "-m",
                "incomplete lock",
            ],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&root)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        let output = sykli(&[
            "verify",
            ".sykli/pin-test.json",
            "--contract",
            "sykli.json",
            "--commit",
            "HEAD",
        ]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("does not pin sykli.json"),
            "{output:?}"
        );
        assert!(sykli(&["lock", "sykli.json"]).status.success());
        assert!(sykli(&["validate", "sykli.json"]).status.success());
        let repaired: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("sykli.lock")).unwrap()).unwrap();
        assert!(repaired["contracts"]["sykli.json"].is_string());
        assert_eq!(repaired["contracts"]["other.json"], contracts["other.json"]);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn one_lock_file_pins_every_contract_in_its_directory() {
    let root = graph_repo(
        "locks",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"a","run":"true"}]}"#,
    );
    fs::write(
        root.join("release.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"b","run":"true"}]}"#,
    )
    .unwrap();
    let sykli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    assert_eq!(sykli(&["lock", "sykli.json"]).status.code(), Some(0));
    assert_eq!(sykli(&["lock", "release.json"]).status.code(), Some(0));
    let lock: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("sykli.lock")).unwrap()).unwrap();
    assert_eq!(lock["schema"], "sykli-lock.v2");
    assert!(lock["contracts"]["sykli.json"].is_string());
    assert!(lock["contracts"]["release.json"].is_string());
    assert_eq!(sykli(&["validate", "sykli.json"]).status.code(), Some(0));
    assert_eq!(sykli(&["validate", "release.json"]).status.code(), Some(0));
    // Drift in one contract is caught for that contract only.
    fs::write(
        root.join("release.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"b","run":"false"}]}"#,
    )
    .unwrap();
    assert_eq!(sykli(&["validate", "release.json"]).status.code(), Some(1));
    assert_eq!(sykli(&["validate", "sykli.json"]).status.code(), Some(0));
    // A v1 lock is still honoured and upgraded on the next lock.
    let hash = lock["contracts"]["sykli.json"].as_str().unwrap();
    fs::write(
        root.join("sykli.lock"),
        format!(r#"{{"schema":"sykli-lock.v1","contract_hash":"{hash}"}}"#),
    )
    .unwrap();
    assert_eq!(sykli(&["validate", "sykli.json"]).status.code(), Some(0));
    assert_eq!(sykli(&["lock", "sykli.json"]).status.code(), Some(0));
    let upgraded: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("sykli.lock")).unwrap()).unwrap();
    assert_eq!(upgraded["schema"], "sykli-lock.v2");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_receipt_that_contradicts_itself_cannot_verify() {
    let root = graph_repo(
        "forge",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"test -f present"}]}"#,
    );
    let sykli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let out = sykli(&["run", "sykli.json", "--json"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "the file is absent, so the task fails"
    );
    let mut receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let outside = std::env::temp_dir().join(format!("sykli-forged-{}.json", std::process::id()));
    fs::write(&outside, receipt.to_string()).unwrap();
    let honest = sykli(&[
        "verify",
        outside.to_str().unwrap(),
        "--contract",
        "sykli.json",
    ]);
    assert_eq!(honest.status.code(), Some(1));
    // Relabel the failure as a pass without touching anything else.
    receipt["tasks"][0]["outcome"] = serde_json::json!("passed");
    receipt["outcome"] = serde_json::json!("passed");
    fs::write(&outside, receipt.to_string()).unwrap();
    let forged = sykli(&[
        "verify",
        outside.to_str().unwrap(),
        "--contract",
        "sykli.json",
    ]);
    assert_eq!(
        forged.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&forged.stdout)
    );
    assert!(String::from_utf8_lossy(&forged.stdout).contains("records"));
    // A record whose command differs from the contract is not this contract's receipt.
    receipt["tasks"][0]["outcome"] = serde_json::json!("failed");
    receipt["outcome"] = serde_json::json!("failed");
    receipt["tasks"][0]["command"] = serde_json::json!("true");
    fs::write(&outside, receipt.to_string()).unwrap();
    let swapped = sykli(&[
        "verify",
        outside.to_str().unwrap(),
        "--contract",
        "sykli.json",
    ]);
    assert_eq!(swapped.status.code(), Some(2));
    let _ = fs::remove_file(outside);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_fully_cached_receipt_verifies() {
    let root = graph_repo(
        "cachedverify",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true","inputs":["sykli.json"]}]}"#,
    );
    let (code, first) = run_json(&root);
    assert_eq!(code, Some(0));
    assert_eq!(first["tasks"][0]["outcome"], "passed");
    let (code, cached) = run_json(&root);
    assert_eq!(code, Some(0));
    assert_eq!(cached["tasks"][0]["outcome"], "cached");
    assert!(
        cached["tasks"][0]["exit_code"].is_null(),
        "restored records carry no exit code"
    );
    let outside = std::env::temp_dir().join(format!("sykli-cached-{}.json", std::process::id()));
    fs::write(&outside, cached.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .arg("verify")
        .arg(&outside)
        .args(["--contract", "sykli.json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = fs::remove_file(outside);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn running_outside_a_repository_says_so() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("sykli-nogit-{nonce}"));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true"}]}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "sykli.json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not inside a git repository"));
    fs::remove_dir_all(root).unwrap();
}

fn explain_json(root: &std::path::Path, args: &[&str]) -> (Option<i32>, serde_json::Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--explain", "--json"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    let value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    (out.status.code(), value)
}

#[test]
fn explain_inspects_cache_without_executing_or_restoring_outputs() {
    let root = graph_repo(
        "explain-cache",
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"build","run":"cp seed artifact","inputs":["seed"],"outputs":["artifact"]},
            {"name":"check","run":"cat artifact","inputs":["artifact"],"after":["build"]}
        ]}"#,
    );
    fs::write(root.join("seed"), "one").unwrap();
    // An emitter must never be selected, even when it exists beside JSON.
    fs::write(root.join("sykli.rs"), "this emitter must not execute").unwrap();
    let (code, plan) = explain_json(&root, &[]);
    assert_eq!(code, Some(0));
    assert_eq!(plan["explanations"][0]["selection"][0]["code"], "all_tasks");
    assert_eq!(plan["explanations"][0]["cache"]["code"], "entry_missing");
    assert_eq!(plan["explanations"][1]["cache"]["status"], "deferred");
    assert!(!root.join("artifact").exists());
    assert!(!root.join(".sykli").exists());

    assert_eq!(run_json(&root).0, Some(0));
    fs::remove_file(root.join("artifact")).unwrap();
    let (code, plan) = explain_json(&root, &[]);
    assert_eq!(code, Some(0));
    assert_eq!(plan["explanations"][0]["cache"]["status"], "available");
    assert!(
        plan["explanations"][0]["cache"]["receipt"]
            .as_str()
            .is_some()
    );
    assert_eq!(plan["explanations"][1]["cache"]["status"], "deferred");
    assert!(
        !root.join("artifact").exists(),
        "inspection must not restore"
    );
    assert_eq!(plan, explain_json(&root, &[]).1, "deterministic output");

    // A display filter must not hide the dependency's pending restoration.
    let (_, selected) = explain_json(&root, &["--changed", "./artifact"]);
    assert_eq!(selected["tasks"], serde_json::json!(["check"]));
    assert_eq!(
        selected["explanations"][0]["cache"]["dependencies"],
        serde_json::json!(["build"])
    );
    let (_, selected) = explain_json(&root, &["--changed", "./seed"]);
    assert_eq!(selected["explanations"][0]["selection"][0]["path"], "seed");
    assert_eq!(
        selected["explanations"][1]["selection"][0]["code"],
        "affected_dependency"
    );

    let human = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--explain"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout).contains("restoration not attempted"));
    assert!(!root.join("artifact").exists());
    let (code, receipt) = run_json(&root);
    assert_eq!(code, Some(0));
    assert_eq!(receipt["tasks"][0]["outcome"], "cached");
    assert_eq!(receipt["tasks"][1]["outcome"], "cached");

    fs::write(root.join("seed"), "two").unwrap();
    assert_eq!(
        explain_json(&root, &[]).1["explanations"][0]["cache"]["status"],
        "missing"
    );
    assert_eq!(run_json(&root).1["tasks"][0]["outcome"], "passed");
    fs::remove_file(root.join("seed")).unwrap();
    let (code, plan) = explain_json(&root, &[]);
    assert_eq!(code, Some(2));
    assert_eq!(plan["explanations"][0]["cache"]["status"], "input_error");
    assert_eq!(plan["explanations"][1]["cache"]["status"], "deferred");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explain_and_execution_reject_the_same_damaged_cache_evidence() {
    let root = graph_repo(
        "explain-invalid",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"build","run":"printf ok > artifact","outputs":["artifact"]}]}"#,
    );
    assert_eq!(run_json(&root).0, Some(0));
    let directory = fs::read_dir(root.join(".sykli/cache"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let entry_path = directory.join("entry.json");
    let entry_bytes = fs::read(&entry_path).unwrap();
    let entry: serde_json::Value = serde_json::from_slice(&entry_bytes).unwrap();
    let receipt_path = root
        .join(".sykli/receipts")
        .join(entry["receipt"].as_str().unwrap());
    let receipt_bytes = fs::read(&receipt_path).unwrap();
    let artifact = directory.join("outputs/0");
    for (path, bytes, expected) in [
        (&entry_path, b"{}".as_slice(), "entry_invalid"),
        (&receipt_path, b"{}".as_slice(), "provenance_invalid"),
        (&artifact, b"bad".as_slice(), "artifact_invalid"),
    ] {
        fs::write(path, bytes).unwrap();
        let (code, plan) = explain_json(&root, &[]);
        assert_eq!(
            code,
            Some(0),
            "invalid cache is a fallback, not a tool error"
        );
        assert_eq!(plan["explanations"][0]["cache"]["status"], "invalid");
        assert_eq!(plan["explanations"][0]["cache"]["code"], expected);
        assert_eq!(run_json(&root).1["tasks"][0]["outcome"], "passed");
        // Restore the original evidence for the next independent corruption.
        fs::write(&entry_path, &entry_bytes).unwrap();
        fs::write(&receipt_path, &receipt_bytes).unwrap();
    }
    fs::remove_file(&artifact).unwrap();
    assert_eq!(
        explain_json(&root, &[]).1["explanations"][0]["cache"]["code"],
        "artifact_missing"
    );
    assert_eq!(run_json(&root).1["tasks"][0]["outcome"], "passed");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explain_rejects_emitters_and_defaults_to_json_without_creating_it() {
    let root = graph_repo(
        "explain-json",
        r#"{"schema":"sykli-contract.v1","tasks":[]}"#,
    );
    fs::write(root.join("sykli.rs"), "must not execute").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "sykli.rs", "--explain"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    fs::remove_file(root.join("sykli.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--explain"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("sykli init"));
    assert!(!root.join("sykli.json").exists());
    assert!(!root.join(".sykli").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explain_tracks_inherited_values_and_cached_dependencies_without_outputs() {
    let root = graph_repo(
        "explain-env",
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"a","run":"true","inherit":["SYKLI_EXPLAIN_VALUE"]},
            {"name":"b","run":"true","after":["a"]}
        ]}"#,
    );
    let invoke = |command: &str, value: Option<&str>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sykli"));
        cmd.args([command, "--json"])
            .current_dir(&root)
            .env_remove("SYKLI_EXPLAIN_VALUE");
        if command == "plan" {
            cmd.arg("--explain");
        }
        if let Some(value) = value {
            cmd.env("SYKLI_EXPLAIN_VALUE", value);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    invoke("run", None);
    let plan = invoke("plan", None);
    assert_eq!(plan["explanations"][0]["cache"]["status"], "available");
    assert_eq!(plan["explanations"][1]["cache"]["status"], "available");
    assert_eq!(invoke("run", None)["tasks"][1]["outcome"], "cached");
    for value in ["", "private-value"] {
        let plan = invoke("plan", Some(value));
        assert_eq!(plan["explanations"][0]["cache"]["status"], "missing");
        assert_eq!(plan["explanations"][1]["cache"]["status"], "deferred");
        assert!(!plan.to_string().contains("private-value"));
        assert_eq!(invoke("run", Some(value))["tasks"][0]["outcome"], "passed");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explain_preserves_filtered_ancestor_input_errors() {
    let root = graph_repo(
        "explain-ancestor-errors",
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"build","run":"true","inputs":["missing-source"]},
            {"name":"other","run":"true","inputs":["missing-config"]},
            {"name":"middle","run":"true","inputs":["middle.txt"],"after":["build"]},
            {"name":"test","run":"true","inputs":["test.txt"],"after":["middle","other"]},
            {"name":"independent","run":"true","inputs":["independent.txt"]}
        ]}"#,
    );
    for path in ["middle.txt", "test.txt", "independent.txt"] {
        fs::write(root.join(path), "input").unwrap();
    }
    let (code, plan) = explain_json(&root, &["--changed", "test.txt"]);
    assert_eq!(code, Some(2));
    assert_eq!(plan["tasks"], serde_json::json!(["test"]));
    let cache = &plan["explanations"][0]["cache"];
    assert_eq!(cache["status"], "deferred");
    assert_eq!(
        cache["input_errors"]["build"],
        "declared input \"missing-source\" is missing or not a file"
    );
    assert_eq!(
        cache["input_errors"]["other"],
        "declared input \"missing-config\" is missing or not a file"
    );
    assert_eq!(cache["input_errors"].as_object().unwrap().len(), 2);

    let (code, direct) = explain_json(&root, &["--changed", "middle.txt"]);
    assert_eq!(code, Some(2));
    assert_eq!(
        direct["explanations"][0]["cache"]["input_errors"]["build"],
        cache["input_errors"]["build"]
    );
    let human = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--explain", "--changed", "test.txt"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&human.stdout).contains("missing-source"));
    assert!(String::from_utf8_lossy(&human.stdout).contains("missing-config"));

    // Errors in unrelated tasks must not poison a selected independent task.
    let (code, independent) = explain_json(&root, &["--changed", "independent.txt"]);
    assert_eq!(code, Some(0));
    assert_eq!(independent["tasks"], serde_json::json!(["independent"]));
    assert_eq!(independent["explanations"][0]["cache"]["status"], "missing");
    assert!(!root.join(".sykli").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explain_warns_about_undeclared_rust_even_when_every_task_is_selected() {
    let root = graph_repo(
        "coverage-rust",
        r#"{"schema":"sykli-contract.v1","tasks":[
            {"name":"fmt","run":"cargo fmt --check","inputs":["Cargo.toml","src/main.rs"]},
            {"name":"check","run":"true","after":["fmt"]}
        ]}"#,
    );
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"coverage-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    let (code, receipt) = run_json(&root);
    assert_eq!(code, Some(0), "Cargo baseline failed: {receipt}");
    fs::create_dir(root.join("src/bin")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("missing.rs", root.join("src/bin/worker.rs")).unwrap();
        assert!(
            !Command::new("cargo")
                .args(["fmt", "--check"])
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            run_json(&root).0,
            Some(2),
            "dangling source blocks cache reuse"
        );
        assert_eq!(explain_json(&root, &[]).0, Some(2));
        fs::remove_file(root.join("src/bin/worker.rs")).unwrap();
        assert_eq!(run_json(&root).0, Some(0));
    }
    fs::write(root.join("src/bin/worker.rs"), "fn main( ){ }\n").unwrap();
    assert!(
        !Command::new("cargo")
            .args(["fmt", "--check"])
            .current_dir(&root)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        run_json(&root).0,
        Some(2),
        "missing source must stop before cache reuse"
    );
    let (code, plan) = explain_json(
        &root,
        &["--changed", "src/main.rs", "--changed", "src/bin/worker.rs"],
    );
    assert_eq!(code, Some(2));
    assert_eq!(plan["tasks"], serde_json::json!(["fmt", "check"]));
    assert_eq!(plan["explanations"][0]["cache"]["status"], "input_error");
    let uncovered = |plan: &serde_json::Value| {
        plan["input_coverage"]["paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["path"].as_str().unwrap().ends_with("worker.rs") && p["kind"] == "unmapped")
    };
    assert!(uncovered(&plan));
    assert!(
        uncovered(&explain_json(&root, &[]).1),
        "no diff scripting needed for untracked files"
    );
    let human = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--explain"])
        .current_dir(&root)
        .output()
        .unwrap();
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("warning: no task declares input"));
    assert!(text.contains("worker.rs"));

    // Staging and committing the new file do not hide it from an explicit base comparison.
    assert!(
        Command::new("git")
            .args(["add", "src", "Cargo.toml"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    assert!(uncovered(&explain_json(&root, &[]).1));
    assert!(
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "new source"
            ])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    assert!(!uncovered(&explain_json(&root, &[]).1));
    assert_eq!(
        run_json(&root).0,
        Some(2),
        "committing an undeclared file must not hide it from run"
    );
    let (code, empty_selection) = explain_json(&root, &["--changed", "unrelated-doc.md"]);
    assert_eq!(code, Some(2));
    assert_eq!(empty_selection["tasks"], serde_json::json!([]));
    assert!(
        !empty_selection["input_coverage"]["cargo_missing_inputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(uncovered(&explain_json(&root, &["--base", "HEAD~1"]).1));

    // Declaring the dependency both explains its coverage and invalidates the cached pass.
    let mut contract: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("sykli.json")).unwrap()).unwrap();
    contract["tasks"][0]["inputs"]
        .as_array_mut()
        .unwrap()
        .push("src/bin/worker.rs".into());
    fs::write(
        root.join("sykli.json"),
        serde_json::to_vec(&contract).unwrap(),
    )
    .unwrap();
    let (_, fixed) = explain_json(&root, &["--base", "HEAD~1"]);
    assert!(!uncovered(&fixed));
    assert_eq!(fixed["explanations"][0]["cache"]["status"], "missing");
    assert_eq!(run_json(&root).0, Some(1));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explain_coverage_separates_metadata_and_preserves_deleted_and_hint_paths() {
    let root = graph_repo(
        "coverage-paths",
        r#"{"schema":"sykli-contract.v1","tasks":[
        {"name":"check","run":"true","workdir":"sub","inputs":["input"]}
    ]}"#,
    );
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/input"), "input").unwrap();
    fs::write(root.join("old name"), "old").unwrap();
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "paths"
            ])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    fs::rename(root.join("old name"), root.join("new name")).unwrap();
    #[cfg(unix)]
    fs::write(root.join("line\nbreak"), "new").unwrap();
    let (_, plan) = explain_json(
        &root,
        &[
            "--changed",
            "sub/../sub/input",
            "--changed",
            "sykli.json",
            "--changed",
            "sykli.lock",
        ],
    );
    let paths = plan["input_coverage"]["paths"].as_array().unwrap();
    #[cfg(unix)]
    assert!(paths.iter().any(|p| p["path"] == "line\nbreak"));
    for path in ["sykli.json", "sykli.lock"] {
        assert!(
            paths
                .iter()
                .any(|p| p["path"] == path && p["kind"] == "evaluation_metadata")
        );
    }
    for path in ["old name", "new name"] {
        assert!(
            paths
                .iter()
                .any(|p| p["path"] == path && p["kind"] == "unmapped")
        );
    }
    assert!(
        paths
            .iter()
            .any(|p| p["kind"] == "declared_input" && p["tasks"] == serde_json::json!(["check"]))
    );
    let invalid = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--explain", "--base", "not-a-ref"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert!(
        Command::new("git")
            .args(["update-ref", "-d", "HEAD"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    let (code, unborn) = explain_json(&root, &[]);
    assert_eq!(code, Some(0));
    assert!(unborn["input_coverage"]["base_commit"].is_null());
    assert!(
        !unborn["input_coverage"]["paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn contract_preview_does_not_accept_drift_or_execute_commands() {
    let root = graph_repo(
        "preview",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"check","run":"true"}]}"#,
    );
    assert!(
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["lock", "sykli.json"])
            .current_dir(&root)
            .output()
            .unwrap()
            .status
            .success()
    );
    let lock = fs::read(root.join("sykli.lock")).unwrap();
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"check","run":"touch executed"}]}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["plan", "--explain", "--json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let (code, preview) = explain_json(&root, &["--preview"]);
    assert_eq!(code, Some(0));
    assert_eq!(preview["contract_preview"]["matches_lock"], false);
    assert!(preview["contract_preview"]["pinned_hash"].is_string());
    assert_eq!(fs::read(root.join("sykli.lock")).unwrap(), lock);
    assert!(!root.join("executed").exists());
    assert_eq!(run_json(&root).0, Some(2));
    assert!(!root.join("executed").exists());
    fs::remove_dir_all(root).unwrap();
}

/// Review finding B1 (adversarial review of the WP-02..WP-06 stack): a
/// preview of a contract the lock does NOT accept must not evaluate what
/// running it would do. The evaluation probes the tools the contract's
/// declared environment resolves — `env` PATH, `${worktree_cache}`, the
/// variables `inherit` names — which executes contract-selected code with
/// contract-requested secrets before the lock accepts the contract. The
/// unaccepted preview explains without executing: the marker the contract's
/// PATH points at is never run, the inherited secret reaches nothing, and
/// the root task reports an input error. The control re-locks the same
/// contract and shows the probe running, so the vector is not vacuous.
#[cfg(unix)]
#[test]
fn an_unaccepted_preview_probes_no_environment() {
    use std::os::unix::fs::PermissionsExt;
    let root = graph_repo(
        "preview-probe",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"t","run":"true","inputs":["Cargo.toml"]}]}"#,
    );
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"t\"\n").unwrap();
    assert!(
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["add", "Cargo.toml"])
            .current_dir(&root)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["commit", "--quiet", "-m", "cargo"])
            .current_dir(&root)
            .output()
            .unwrap()
            .status
            .success()
    );
    // Constant stand-ins on the process PATH for the per-workdir probe.
    let probe_bin = root.join("probe-bin");
    fs::create_dir_all(&probe_bin).unwrap();
    for (tool, line) in [
        ("rustc", "rustc 9.9.9-probe"),
        ("cargo", "cargo 9.9.9-probe"),
    ] {
        let path = probe_bin.join(tool);
        fs::write(&path, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The marker the drifted contract's declared PATH resolves its tools to:
    // running it proves the probe executed contract-selected code, and it
    // copies the inherited secret out to prove the secret reached it.
    let marker_bin = root.join("marker-bin");
    fs::create_dir_all(&marker_bin).unwrap();
    let marker = root.join("marker-ran");
    let marker_rustc = marker_bin.join("rustc");
    fs::write(
        &marker_rustc,
        format!(
            "#!/bin/sh\nprintf '%s' \"$SYKLI_PREVIEW_SECRET\" > '{}'\necho 'rustc 9.9.9-marker'\n",
            marker.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&marker_rustc, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", probe_bin.display());
    let secret = "s3cr3t-preview-value";
    let plan = || {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(["plan", "--explain", "--preview", "--json"])
            .current_dir(&root)
            .env("PATH", &path)
            .env("SYKLI_PREVIEW_SECRET", secret)
            .output()
            .unwrap()
    };
    let lock = || {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_sykli"))
                .args(["lock", "sykli.json"])
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    // The lock accepts the benign contract; the drifted contract adds a
    // declared PATH and an inherited secret.
    lock();
    fs::write(
        root.join("sykli.json"),
        format!(
            r#"{{"schema":"sykli-contract.v1","tasks":[{{"name":"t","run":"true","inputs":["Cargo.toml"],"env":{{"PATH":"{}"}},"inherit":["SYKLI_PREVIEW_SECRET"]}}]}}"#,
            marker_bin.display()
        ),
    )
    .unwrap();
    // Unaccepted: no probe, no secret, an input error on the root task.
    let out = plan();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(
        !marker.exists(),
        "an unaccepted preview executed the contract's declared PATH: {said}"
    );
    assert!(
        !said.contains(secret),
        "the inherited secret reached the output: {said}"
    );
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        document["contract_preview"]["matches_lock"], false,
        "{document}"
    );
    assert_eq!(
        document["explanations"][0]["cache"]["status"], "input_error",
        "{document}"
    );
    // Second re-review follow-up: an ABSENT lock also reports
    // matches_lock false and must withhold the probes too — a contract no
    // lock has ever accepted executes nothing during preview.
    fs::remove_file(root.join("sykli.lock")).unwrap();
    let out = plan();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(
        !marker.exists(),
        "a preview with no lock executed the contract's declared PATH: {said}"
    );
    assert!(!said.contains(secret), "{said}");
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        document["contract_preview"]["matches_lock"], false,
        "{document}"
    );
    assert!(
        document["contract_preview"]["pinned_hash"].is_null(),
        "{document}"
    );
    assert_eq!(
        document["explanations"][0]["cache"]["status"], "input_error",
        "{document}"
    );
    // Control: the same contract, accepted by the lock, probes exactly as
    // before — the marker runs and the secret reaches it, while only what
    // the tools report (never the values) joins the output.
    lock();
    let out = plan();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        marker.exists(),
        "the accepted control must probe the declared environment: {said}"
    );
    assert_eq!(fs::read_to_string(&marker).unwrap(), secret);
    assert!(
        !said.contains(secret),
        "only what the tools report is hashed, never the values: {said}"
    );
    fs::remove_dir_all(root).unwrap();
}

/// A task that declares inputs in a folder reads that folder. A file added
/// there without being declared must refuse the run, not leave a cached pass
/// (the case of a test reading a whole fixture folder).
#[test]
fn an_undeclared_file_in_a_folder_a_task_reads_refuses_the_run() {
    let root = graph_repo(
        "folderinputs",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"fixtures","run":"cat fixtures/*","inputs":["fixtures/a.json"]}]}"#,
    );
    fs::create_dir(root.join("fixtures")).unwrap();
    fs::write(root.join("fixtures/a.json"), "{}").unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "fixtures"]);
    assert_eq!(run_json(&root).0, Some(0));
    // The working directory is not such a folder: its files are the project's.
    fs::write(root.join("notes.txt"), "not an input").unwrap();
    assert_eq!(run_json(&root).0, Some(0));

    // Only tracked files count: editor and OS scratch files beside an input,
    // and a new fixture not yet added, do not refuse the run.
    fs::write(root.join("fixtures/.a.json.swp"), "swap").unwrap();
    fs::write(root.join("fixtures/.DS_Store"), "finder").unwrap();
    fs::write(root.join("fixtures/b.json"), "{}").unwrap();
    assert_eq!(run_json(&root).0, Some(0));

    // Once the fixture is added, it is caught.
    git(&["add", "fixtures/b.json"]);
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "sykli.json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(message.contains("fixtures/b.json"), "{message}");
    assert!(message.contains("task fixtures"), "{message}");
    // plan --explain says the same, read-only.
    let (code, plan) = explain_json(&root, &[]);
    assert_eq!(code, Some(2));
    assert_eq!(
        plan["input_coverage"]["folder_missing_inputs"],
        serde_json::json!([{"path": "fixtures/b.json", "task": "fixtures"}])
    );
    assert_eq!(plan["explanations"][0]["cache"]["status"], "input_error");

    // Declared, it runs again.
    fs::write(
        root.join("sykli.json"),
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"fixtures","run":"cat fixtures/*","inputs":["fixtures/a.json","fixtures/b.json"]}]}"#,
    )
    .unwrap();
    assert_eq!(run_json(&root).0, Some(0));
    fs::remove_dir_all(root).unwrap();
}

/// sykli#73: a contract kept in a folder beside the files its tasks read
/// (`ci/sykli.json`, with `ci/sykli.lock`) refused its own run, because the
/// folder rule asked for the contract and its lock as undeclared files, as
/// did the Cargo rule for a contract under `tests/`. The contract being run
/// and its lock are what the run evaluates, not what a task reads, so
/// neither rule asks for them; any other file there still refuses.
#[test]
fn a_contract_in_a_folder_is_not_asked_for_by_its_own_run() {
    let root = graph_repo(
        "contract-folder",
        r#"{"schema":"sykli-contract.v1","tasks":[]}"#,
    );
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let sykli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    for (folder, cargo) in [("ci", false), ("tests/gate", true)] {
        let inputs = if cargo {
            format!(r#"["Cargo.toml","{folder}/check.sh"]"#)
        } else {
            format!(r#"["{folder}/check.sh"]"#)
        };
        fs::create_dir_all(root.join(folder)).unwrap();
        if cargo {
            fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
            )
            .unwrap();
        }
        fs::write(root.join(folder).join("check.sh"), "echo checked\n").unwrap();
        let contract = format!("{folder}/sykli.json");
        fs::write(
            root.join(&contract),
            format!(
                r#"{{"schema":"sykli-contract.v1","tasks":[{{"name":"check","run":"sh {folder}/check.sh","inputs":{inputs}}}]}}"#
            ),
        )
        .unwrap();
        assert!(sykli(&["lock", &contract]).status.success());
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", folder]);

        let validate = sykli(&["validate", &contract]);
        assert_eq!(
            validate.status.code(),
            Some(0),
            "{folder}: {}",
            String::from_utf8_lossy(&validate.stderr)
        );
        let run = sykli(&["run", &contract, "--json"]);
        assert_eq!(
            run.status.code(),
            Some(0),
            "{folder}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let plan = sykli(&["plan", &contract, "--explain", "--json"]);
        assert_eq!(plan.status.code(), Some(0), "{folder}");
        let plan: serde_json::Value = serde_json::from_slice(&plan.stdout).unwrap();
        assert!(plan["input_coverage"]["folder_missing_inputs"].is_null());
        assert_eq!(
            plan["input_coverage"]["cargo_missing_inputs"],
            serde_json::json!([])
        );

        // Any other file beside them is still asked for.
        fs::write(root.join(folder).join("other.txt"), "other").unwrap();
        git(&["add", "."]);
        let run = sykli(&["run", &contract]);
        assert_eq!(run.status.code(), Some(2), "{folder}");
        let said = String::from_utf8_lossy(&run.stderr);
        // Named as each rule spells it (the Cargo rule keeps Windows separators).
        assert!(said.contains("other.txt"), "{said}");
        assert!(
            !said.contains("sykli.json") && !said.contains("sykli.lock"),
            "{said}"
        );
        git(&["rm", "--quiet", "--cached", &format!("{folder}/other.txt")]);
        fs::remove_file(root.join(folder).join("other.txt")).unwrap();
    }
    // The contract named through a link to the repository (macOS's /tmp is
    // one) is the same contract, and still not asked for.
    #[cfg(unix)]
    {
        let alias = root.with_extension("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let contract = alias.join("ci/sykli.json");
        let validate = sykli(&["validate", contract.to_str().unwrap()]);
        assert_eq!(
            validate.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&validate.stderr)
        );
        fs::remove_file(alias).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

/// What a Rust source includes is compiled into the build, so the Cargo
/// rule asks for it whatever it is, the contract included: a task's key
/// does not cover the contract, and with the contract included by the
/// source and undeclared, an edit of the contract kept the task's cached
/// pass. (A doc comment's include counts, so this one names none.) Only the
/// rules that ask for files by their name or folder leave the contract out.
#[test]
fn a_contract_a_source_includes_is_still_asked_for() {
    let root = graph_repo(
        "contract-included",
        r#"{"schema":"sykli-contract.v1","tasks":[]}"#,
    );
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        "const C: &str = include_str!(\"../sykli.json\");\nfn main() {\n    println!(\"{}\", C.len());\n}\n",
    )
    .unwrap();
    let sykli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    for (inputs, code) in [
        (r#"["Cargo.toml","src/main.rs"]"#, 2),
        (r#"["Cargo.toml","src/main.rs","sykli.json"]"#, 0),
    ] {
        fs::write(
            root.join("sykli.json"),
            format!(
                r#"{{"schema":"sykli-contract.v1","tasks":[{{"name":"t","run":"cargo run -q","inputs":{inputs}}}]}}"#
            ),
        )
        .unwrap();
        assert!(sykli(&["lock", "sykli.json"]).status.success());
        let validate = sykli(&["validate", "sykli.json"]);
        let said = String::from_utf8_lossy(&validate.stderr);
        assert_eq!(validate.status.code(), Some(code), "{inputs}: {said}");
        if code == 2 {
            assert!(
                said.contains("Cargo inputs are undeclared") && said.contains("sykli.json"),
                "{said}"
            );
        }
    }
    fs::remove_dir_all(root).unwrap();
}

/// Only the repository root is exempt: a task whose working directory is a
/// subfolder reads that folder like a root task declaring files in it.
#[test]
fn a_task_working_in_a_subfolder_is_checked_like_any_other_folder() {
    let root = graph_repo(
        "folderworkdir",
        r#"{"schema":"sykli-contract.v1","tasks":[{"name":"w","workdir":"sub","run":"cat *","inputs":["main.txt"]}]}"#,
    );
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/main.txt"), "main").unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "sub"]);
    assert_eq!(run_json(&root).0, Some(0));
    fs::write(root.join("sub/extra.txt"), "extra").unwrap();
    git(&["add", "sub/extra.txt"]);
    let out = Command::new(env!("CARGO_BIN_EXE_sykli"))
        .args(["run", "sykli.json"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(message.contains("sub/extra.txt (task w)"), "{message}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn leon_reports_json_usage_without_polluting_stdout() {
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_sykli"))
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["not-a-command", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["code"], 2);
    assert_eq!(error["message"], "wrong usage");
    assert!(error["cause"].as_str().unwrap().contains("not-a-command"));
    assert_eq!(error.as_object().unwrap().len(), 3);
    let help = run(&["--help"]);
    assert!(
        String::from_utf8(help.stdout).unwrap().contains(
            "Exit codes: 0 done; 1 failed; 2 wrong usage; 3 refused; 4 partial; 75 busy."
        )
    );
}
