use sha2::{Digest, Sha256};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Error};
use std::path::Path;
use std::process::{Command, ExitCode};

const DIR: &str = "sdlc.v1";
const PIN: &str = "sdlc.v1.contract";
const FILES: [&str; 4] = [
    "sdlc.v1.json",
    "sdlc.v1.md",
    "sdlc.v1.vectors.json",
    "vectors.rs",
];

fn require_kind(path: &Path, directory: bool) -> io::Result<()> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if (directory && kind.is_dir()) || (!directory && kind.is_file()) {
        Ok(())
    } else {
        Err(Error::other(format!(
            "unexpected file type: {}",
            path.display()
        )))
    }
}

// Read only the four known names, never a path supplied by a pin. Refuse extra
// entries, including directories, before either verifying or replacing a copy.
fn inventory(dir: &Path) -> io::Result<()> {
    require_kind(dir, true)?;
    for item in fs::read_dir(dir)? {
        let item = item?;
        if !item.file_type()?.is_file() || !FILES.iter().any(|name| item.file_name() == *name) {
            return Err(Error::other(format!(
                "unexpected entry: {}",
                item.path().display()
            )));
        }
    }
    Ok(())
}

fn header(commit: &str) -> io::Result<String> {
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(Error::other("expected full Git commit id"));
    }
    Ok(format!(
        "source: agent-tooling/contracts/sdlc.v1\ncommit: {commit}\n"
    ))
}

fn digest(name: &str, data: &[u8]) -> String {
    format!("sha256: {:x} {name}\n", Sha256::digest(data))
}

fn check(vendor: &Path) -> io::Result<()> {
    require_kind(vendor, true)?;
    let dir = vendor.join(DIR);
    inventory(&dir)?;
    let path = vendor.join(PIN);
    require_kind(&path, false)?;
    let pin = fs::read_to_string(path)?;
    let commit = pin
        .lines()
        .nth(1)
        .and_then(|line| line.strip_prefix("commit: "))
        .ok_or_else(|| Error::other("missing commit in pin"))?;
    let mut expected = header(commit)?;
    for name in FILES {
        expected.push_str(&digest(name, &fs::read(dir.join(name))?));
    }
    if expected != pin {
        return Err(Error::other(
            "contract source, file list or digest mismatch",
        ));
    }
    Ok(())
}

fn git(source: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    // A hook in the consumer may export paths pointing at its own repository.
    let output = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_PREFIX")
        .current_dir(source)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(output.stdout)
}

fn stage(source: &Path, revision: &str, stage: &Path) -> io::Result<()> {
    let rev = format!("{revision}^{{commit}}");
    let oid = git(source, &["rev-parse", "--verify", "--end-of-options", &rev])?;
    let commit = String::from_utf8_lossy(&oid);
    let commit = commit.trim();
    let mut pin = header(commit)?;
    fs::create_dir(stage.join(DIR))?;
    for name in FILES {
        let file = if name == "vectors.rs" {
            "sdlc.v1.vectors.rs"
        } else {
            name
        };
        let object = format!("{commit}:agent-tooling/contracts/{file}");
        let bytes = git(source, &["cat-file", "blob", &object])?;
        pin.push_str(&digest(name, &bytes));
        fs::write(stage.join(DIR).join(name), bytes)?;
    }
    fs::write(stage.join(PIN), pin)?;
    check(stage)
}

fn install(vendor: &Path, stage: &Path) -> io::Result<()> {
    let dir = vendor.join(DIR);
    let pin = vendor.join(PIN);
    let previous = stage.join("previous");
    let staged = stage.join(DIR);
    if fs::symlink_metadata(&pin).is_ok() {
        require_kind(&pin, false)?;
    }
    let replacing = dir.try_exists()?;
    if replacing {
        inventory(&dir)?;
        fs::rename(&dir, &previous)?;
    }
    // Both names are on the same filesystem. Move the pin last, restoring
    // the old directory if either move fails.
    let publish = || {
        fs::rename(&staged, &dir)?;
        if let Err(error) = fs::rename(stage.join(PIN), &pin) {
            fs::rename(&dir, &staged)?;
            return Err(error);
        }
        Ok(())
    };
    if let Err(error) = publish() {
        if replacing {
            fs::rename(&previous, &dir)?;
        }
        return Err(error);
    }
    Ok(())
}

fn refresh(vendor: &Path, source: &Path, revision: &str) -> io::Result<()> {
    fs::create_dir_all(vendor)?;
    require_kind(vendor, true)?;
    // Exclusive creation also keeps two writers from interleaving. Leave
    // any interrupted or failed recovery intact for manual inspection.
    let work = vendor.join(".sdlc.v1-staging");
    fs::create_dir(&work)?;
    let result = stage(source, revision, &work).and_then(|()| install(vendor, &work));
    if result.is_err() && work.join("previous").try_exists()? {
        return Err(Error::other(format!(
            "restore the saved copy in {}",
            work.display()
        )));
    }
    fs::remove_dir_all(work)?;
    result
}

fn run() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [vendor, flag] if flag == OsStr::new("--check") => check(Path::new(vendor)),
        [vendor, source, revision] if source != OsStr::new("--check") => refresh(
            Path::new(vendor),
            Path::new(source),
            revision
                .to_str()
                .ok_or_else(|| Error::other("invalid revision"))?,
        ),
        _ => Err(Error::other(
            "usage: vendor-sdlc-contract.sh --check | <contract-checkout> <commit>",
        )),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => {
            println!("sdlc.v1 vendor pin verified");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("sdlc.v1: {error}");
            ExitCode::FAILURE
        }
    }
}

#[test]
fn failed_pin_publish_restores_both_directories() -> io::Result<()> {
    let root = env::temp_dir().join(format!("sdlc-publish-{}", std::process::id()));
    fs::create_dir(&root)?;
    let stage = root.join("stage");
    fs::create_dir(root.join(DIR))?;
    fs::create_dir_all(stage.join(DIR))?;
    fs::write(root.join(PIN), "old pin")?;
    let file = Path::new(DIR).join("vectors.rs");
    fs::write(root.join(&file), "old")?;
    fs::write(stage.join(&file), "new")?;

    // Omit the staged pin: the directory swap succeeds, but publishing cannot.
    assert_eq!(
        install(&root, &stage).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(fs::read(root.join(PIN))?, b"old pin");
    assert_eq!(fs::read(root.join(&file))?, b"old");
    assert_eq!(fs::read(stage.join(&file))?, b"new");
    fs::remove_dir_all(root)
}
