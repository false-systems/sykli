//! Local Leon store. Keep only complete event files in the shared budget;
//! never follow a link, replace another writer's file or prune unrelated data.
use super::protocol::{BUDGET, Occurrence};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(crate) fn directory(common: &Path, create: bool) -> io::Result<PathBuf> {
    if !fs::symlink_metadata(common)?.is_dir() {
        return Err(io::Error::other("expected a real Git directory"));
    }
    let mut path = common.to_owned();
    for component in ["false", "occurrences"] {
        path.push(component);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => continue,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(io::Error::other("expected a real occurrence directory"));
        }
    }
    Ok(path)
}

pub(crate) fn save(common: &Path, event: &Occurrence) -> Result<(), String> {
    if !super::sdlc::writer(&event.source, &event.occurrence_type) {
        return Err("unrecognized local event producer or type".into());
    }
    publish(common, event).map_err(|error| error.to_string())
}

fn publish(common: &Path, event: &Occurrence) -> io::Result<()> {
    if !event.valid() || event.id.contains(['/', '\\', ':']) {
        return Err(io::Error::other("invalid event id"));
    }
    let dir = directory(common, true)?;
    let path = dir.join(format!("{}.json", event.id));
    let bytes = serde_json::to_vec(event)?;
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_nanos();
    let temp = dir.join(format!(".event-{}-{now}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let result = file.write_all(&bytes).and_then(|()| {
        drop(file);
        fs::hard_link(&temp, &path)
    });
    fs::remove_file(temp)?;
    // Re-observing a confirmed landing does not replace the first observation.
    // A symlink, invalid record or different payload is still a conflict.
    if let Err(e) = result {
        if e.kind() != io::ErrorKind::AlreadyExists
            || event.occurrence_type != "land.merged"
            || !same_landing(&path, event)
        {
            return Err(e);
        }
    }
    prune(&dir)
}

fn same_landing(path: &Path, event: &Occurrence) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 65536 {
        return false;
    }
    let Some(old) = fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Occurrence>(&b).ok())
    else {
        return false;
    };
    old.valid()
        && old.id == event.id
        && old.occurrence_type == event.occurrence_type
        && old.data == event.data
        && old.correlation_keys == event.correlation_keys
        && old.causation_id.is_none()
        && old.outcome == event.outcome
        && old.severity == event.severity
}

fn prune(dir: &Path) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json") && entry.file_type()?.is_file() {
            match entry.metadata() {
                Ok(meta) => files.push((meta.modified()?, path)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
        }
    }
    if files.len() <= BUDGET {
        return Ok(());
    }
    files.sort_unstable();
    let mut kept = 0;
    for (_, path) in files.into_iter().rev() {
        // A concurrent producer may already have evicted this record.
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        // Retention needs the envelope, never a copy of the payload.
        let Ok(event) = serde_json::from_reader::<_, Occurrence<serde::de::IgnoredAny>>(
            io::BufReader::new(file),
        ) else {
            continue;
        };
        if !event.valid() || path.file_stem().and_then(|s| s.to_str()) != Some(event.id.as_str()) {
            continue;
        }
        kept += 1;
        if kept > BUDGET {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}
