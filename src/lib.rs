//! Rust emitter for `sykli-contract.v1` execution graphs.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::path::{Component, Path};
use std::sync::Mutex;

pub const CONTRACT_SCHEMA: &str = "sykli-contract.v1";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub schema: String,
    pub tasks: Vec<Task>,
    /// How a change lands on the default branch. None (no `land` key) lands
    /// as before: a passing receipt and a review.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "land"
    )]
    pub land: Option<Land>,
}

/// `land`: what the pre-push hook asks of a push to the default branch
/// besides a passing receipt of the pushed commit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Land {
    /// Whether a `sykli review` against the tip the push replaces is asked.
    #[serde(default)]
    pub review: Review,
    /// Path patterns from the repository's root (`*` within a segment, `**`
    /// across segments; one covers everything under what it matches) whose
    /// change waits for a person's `sykli approve`.
    #[serde(default)]
    pub person: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Review {
    /// A review is asked, as without `land`.
    #[default]
    Required,
    /// A push lands on its proof alone (and a person's word where `person`
    /// asks for it).
    Off,
}

/// `land` as the contract writes it, with every error saying it is about
/// `land`: unknown keys, an unknown `review` and anything but an object are
/// errors, never ignored.
fn land<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Land>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if !value.is_object() {
        return Err(serde::de::Error::custom(
            "land must be an object, such as {\"review\": \"required\", \"person\": [\"AGENTS.md\"]}",
        ));
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(|error| serde::de::Error::custom(format!("land: {error}")))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub name: String,
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// Environment variables passed through from the invoking environment.
    /// Values reach the command; only their digests reach the receipt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherit: Vec<String>,
    /// Files beside a contract kept outside the repository, as paths from
    /// the contract's directory. They join the task's key and receipt, and
    /// the task reaches them as `$SYKLI_CONTRACT_DIR/PATH`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contract_inputs: Vec<String>,
    /// Whether a pass of this task may be reused from the cache. `false`
    /// makes it run on every run, as a deployment must: one that did not run
    /// did not happen. Written only when false, so no other task's key or
    /// contract changes.
    #[serde(default = "reused", skip_serializing_if = "is_reused")]
    pub reuse: bool,
}

fn reused() -> bool {
    true
}

fn is_reused(reuse: &bool) -> bool {
    *reuse
}

pub struct Pipeline {
    contract: Contract,
}

impl Pipeline {
    pub fn new() -> Self {
        Self {
            contract: Contract {
                schema: "sykli-contract.v1".into(),
                tasks: Vec::new(),
                land: None,
            },
        }
    }

    pub fn task(&mut self, name: impl Into<String>) -> TaskBuilder<'_> {
        self.contract.tasks.push(Task {
            name: name.into(),
            run: String::new(),
            workdir: None,
            env: BTreeMap::new(),
            after: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            runtime: None,
            inherit: Vec::new(),
            contract_inputs: Vec::new(),
            reuse: true,
        });
        TaskBuilder {
            task: self.contract.tasks.last_mut().unwrap(),
        }
    }

    pub fn emit(self) {
        if !std::env::args().any(|argument| argument == "--emit") {
            eprintln!("this binary is a Sykli emitter; invoke it through `sykli run`");
            std::process::exit(2);
        }
        if serde_json::to_writer(std::io::stdout().lock(), &self.contract).is_err() {
            eprintln!("could not write the Sykli contract to stdout");
            std::process::exit(2);
        }
        println!();
    }
}

impl Default for Pipeline {
    fn default() -> Self {
        Self::new()
    }
}

pub struct TaskBuilder<'a> {
    task: &'a mut Task,
}

impl TaskBuilder<'_> {
    pub fn run(self, command: impl Into<String>) -> Self {
        self.task.run = command.into();
        self
    }

    pub fn workdir(self, path: impl Into<PathBuf>) -> Self {
        self.task.workdir = Some(path.into());
        self
    }

    pub fn env(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.task.env.insert(name.into(), value.into());
        self
    }

    pub fn after(self, tasks: &[&str]) -> Self {
        self.task.after = tasks.iter().map(|task| (*task).into()).collect();
        self
    }

    pub fn inputs(self, paths: &[&str]) -> Self {
        self.task.inputs = paths.iter().map(|path| (*path).into()).collect();
        self
    }

    pub fn outputs(self, paths: &[&str]) -> Self {
        self.task.outputs = paths.iter().map(|path| (*path).into()).collect();
        self
    }

    pub fn runtime(self, runtime: impl Into<String>) -> Self {
        self.task.runtime = Some(runtime.into());
        self
    }

    /// Pass these environment variables through from the invoking environment.
    pub fn inherit(self, names: &[&str]) -> Self {
        self.task.inherit = names.iter().map(|name| (*name).into()).collect();
        self
    }

    /// `false`: never reuse a pass of this task from the cache; it runs on
    /// every run.
    pub fn reuse(self, reuse: bool) -> Self {
        self.task.reuse = reuse;
        self
    }
}

/// One contract validation or parse failure, named so a caller can tell them
/// apart without reading the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The bytes are not JSON, or not the contract's shape.
    Json(String),
    UnsupportedSchema(String),
    LandPattern {
        pattern: String,
        reason: String,
    },
    EmptyTaskName,
    EmptyCommand {
        task: String,
    },
    UnsupportedRuntime {
        task: String,
    },
    EmptyPath {
        task: String,
        field: String,
    },
    PathOutside {
        task: String,
        field: String,
        path: String,
        root: String,
    },
    DuplicateTaskName {
        name: String,
    },
    InvalidInherit {
        task: String,
        name: String,
    },
    RepeatedInherit {
        task: String,
        name: String,
    },
    UnknownDependency {
        task: String,
        dependency: String,
    },
    DependencyCycle,
    /// The contract document declares no tasks (D-04): a zero-task full graph
    /// cannot issue proof. This is refused on the document, in
    /// `ValidContract::parse`, never in `validate`: a *selection* projected
    /// from a larger contract may validly be empty, and projections are
    /// validated directly, not through the document constructor.
    EmptyGraph,
    /// `canonical_contract` was asked about a hash this process never parsed.
    UnknownContract {
        hash: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(message) => f.write_str(message),
            Self::UnsupportedSchema(schema) => write!(f, "unsupported schema {schema:?}"),
            Self::LandPattern { pattern, reason } => {
                write!(f, "land.person pattern {pattern:?} {reason}")
            }
            Self::EmptyTaskName => f.write_str("task name cannot be empty"),
            Self::EmptyCommand { task } => write!(f, "task {task:?} has an empty command"),
            Self::UnsupportedRuntime { task } => {
                write!(f, "task {task:?} uses an unsupported runtime")
            }
            Self::EmptyPath { task, field } => {
                write!(f, "task {task:?} declares an empty {field} path")
            }
            Self::PathOutside {
                task,
                field,
                path,
                root,
            } => write!(
                f,
                "task {task:?} {field} path {path:?} must stay inside {root}"
            ),
            Self::DuplicateTaskName { name } => write!(f, "duplicate task name {name:?}"),
            Self::InvalidInherit { task, name } => {
                write!(
                    f,
                    "task {task:?} inherits an invalid variable name {name:?}"
                )
            }
            Self::RepeatedInherit { task, name } => write!(
                f,
                "task {task:?} inherits {name:?} twice or alongside a declared env value"
            ),
            Self::UnknownDependency { task, dependency } => {
                write!(f, "task {task:?} depends on unknown task {dependency:?}")
            }
            Self::DependencyCycle => f.write_str("dependency cycle detected"),
            Self::EmptyGraph => f.write_str(
                "the contract declares no tasks; a zero-task graph cannot run or issue proof",
            ),
            Self::UnknownContract { hash } => {
                write!(f, "contract {hash} was not parsed by this process")
            }
        }
    }
}

impl std::error::Error for Error {}

/// A contract that parsed and validated, with its dependency levels and the
/// hash of its canonical JSON. The only constructor parses and validates, so
/// an invalid contract cannot reach the engine through this type.
#[derive(Debug, Clone)]
pub struct ValidContract {
    contract: Contract,
    levels: Vec<Vec<usize>>,
    hash: String,
}

impl ValidContract {
    /// Parse and validate a contract, remembering its canonical JSON so
    /// `canonical_contract` can find it later by hash.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| Error::Json(error.to_string()))?;
        let canonical =
            serde_json::to_vec(&value).map_err(|error| Error::Json(error.to_string()))?;
        let hash = sha256(&canonical);
        let contract: Contract =
            serde_json::from_value(value).map_err(|error| Error::Json(error.to_string()))?;
        let levels = validate(&contract)?;
        // D-04: a zero-task full graph cannot issue proof, so the document is
        // refused here, where every command that runs or judges a contract
        // reads it (`run`, `plan`, `validate`, `lock`, `verify`, the hooks,
        // `resume`). `validate` itself keeps accepting an empty task list: a
        // selection projected from a larger contract may be empty, and the
        // documented behavior there (exit 4, partial) is unchanged.
        if contract.tasks.is_empty() {
            return Err(Error::EmptyGraph);
        }
        // Remember only a document that is a contract: a hash nothing can run
        // is never asked for again.
        let mut parsed = CANONICAL_CONTRACTS.lock().unwrap();
        if !parsed.iter().any(|(known, _)| known == &hash) {
            parsed.push((hash.clone(), canonical));
        }
        drop(parsed);
        Ok(Self {
            contract,
            levels,
            hash,
        })
    }

    pub fn contract(&self) -> &Contract {
        &self.contract
    }

    pub fn levels(&self) -> &[Vec<usize>] {
        &self.levels
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    /// The validated parts, for callers that thread them through.
    pub fn into_parts(self) -> (Contract, Vec<Vec<usize>>, String) {
        (self.contract, self.levels, self.hash)
    }
}

static CANONICAL_CONTRACTS: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());

/// A contract's canonical JSON, as this process parsed it.
pub fn canonical_contract(hash: &str) -> Result<String, Error> {
    CANONICAL_CONTRACTS
        .lock()
        .unwrap()
        .iter()
        .find(|(known, _)| known == hash)
        .and_then(|(_, bytes)| String::from_utf8(bytes.clone()).ok())
        .ok_or_else(|| Error::UnknownContract {
            hash: hash.to_string(),
        })
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The dependency levels of a contract that parsed, or the first thing that
/// makes it not a contract. Validation covers the schema, each task's name,
/// command, runtime, paths and inherited variables, `land.person` patterns,
/// the dependency names, and cycles.
pub fn validate(contract: &Contract) -> Result<Vec<Vec<usize>>, Error> {
    if contract.schema != CONTRACT_SCHEMA {
        return Err(Error::UnsupportedSchema(contract.schema.clone()));
    }
    if let Some(declared) = &contract.land {
        validate_land(declared)?;
    }

    let mut names = HashMap::with_capacity(contract.tasks.len());
    for (index, task) in contract.tasks.iter().enumerate() {
        if task.name.trim().is_empty() {
            return Err(Error::EmptyTaskName);
        }
        if task.run.trim().is_empty() {
            return Err(Error::EmptyCommand {
                task: task.name.clone(),
            });
        }
        if task
            .runtime
            .as_deref()
            .is_some_and(|runtime| runtime != "shell")
        {
            return Err(Error::UnsupportedRuntime {
                task: task.name.clone(),
            });
        }
        if let Some(workdir) = &task.workdir {
            validate_contract_path(&task.name, "workdir", workdir)?;
        }
        for input in &task.inputs {
            validate_contract_path(&task.name, "input", Path::new(input))?;
        }
        for output in &task.outputs {
            validate_contract_path(&task.name, "output", Path::new(output))?;
        }
        for input in &task.contract_inputs {
            validate_path_within(
                &task.name,
                "contract input",
                Path::new(input),
                "the contract's directory",
            )?;
        }
        if names.insert(task.name.as_str(), index).is_some() {
            return Err(Error::DuplicateTaskName {
                name: task.name.clone(),
            });
        }
        let mut inherited = HashSet::new();
        for name in &task.inherit {
            let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if !valid {
                return Err(Error::InvalidInherit {
                    task: task.name.clone(),
                    name: name.clone(),
                });
            }
            if !inherited.insert(name.as_str()) || task.env.contains_key(name) {
                return Err(Error::RepeatedInherit {
                    task: task.name.clone(),
                    name: name.clone(),
                });
            }
        }
    }

    let mut dependents = vec![Vec::new(); contract.tasks.len()];
    let mut pending = vec![0; contract.tasks.len()];
    for (index, task) in contract.tasks.iter().enumerate() {
        for dependency in &task.after {
            let Some(&dependency_index) = names.get(dependency.as_str()) else {
                return Err(Error::UnknownDependency {
                    task: task.name.clone(),
                    dependency: dependency.clone(),
                });
            };
            dependents[dependency_index].push(index);
            pending[index] += 1;
        }
    }

    let mut ready: VecDeque<_> = pending
        .iter()
        .enumerate()
        .filter_map(|(index, &count)| (count == 0).then_some(index))
        .collect();
    let mut visited = 0;
    let mut levels = Vec::new();
    while !ready.is_empty() {
        let level: Vec<_> = ready.drain(..).collect();
        visited += level.len();
        for &index in &level {
            for &dependent in &dependents[index] {
                pending[dependent] -= 1;
                if pending[dependent] == 0 {
                    ready.push_back(dependent);
                }
            }
        }
        levels.push(level);
    }

    if visited != contract.tasks.len() {
        return Err(Error::DependencyCycle);
    }
    Ok(levels)
}

/// Every contract path is repository-relative by construction: an input, output
/// or workdir is joined onto the root before it is read, written, or restored
/// from cache. A path that climbs out of that root, or names a root of its own,
/// reaches files the contract was never granted.
///
/// Rejecting `is_absolute()` alone is not enough. On Windows `C:build` is
/// drive-relative and reports `is_absolute() == false`, yet resolves against
/// that drive's current directory rather than the repository. Refusing the
/// prefix and root components covers every spelling on every platform, and
/// `components()` preserves `..` rather than resolving it, so a climb is still
/// visible here.
///
/// This is a check on what a contract may *declare*. A declared path that stays
/// inside the tree can still resolve outside it through a symlink; that is a
/// property of the work tree, not of the contract, and is refused where the
/// work tree is judged, before any task runs (`through_links_out`, sykli#54).
fn validate_contract_path(task: &str, field: &str, path: &Path) -> Result<(), Error> {
    validate_path_within(task, field, path, "the repository")
}

/// `validate_contract_path` for a path from `root`: a contract input stays
/// inside the contract's directory as an input stays inside the repository.
fn validate_path_within(task: &str, field: &str, path: &Path, root: &str) -> Result<(), Error> {
    if path.as_os_str().is_empty() {
        return Err(Error::EmptyPath {
            task: task.to_string(),
            field: field.to_string(),
        });
    }
    for component in path.components() {
        match component {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(Error::PathOutside {
                    task: task.to_string(),
                    field: field.to_string(),
                    path: path.display().to_string(),
                    root: root.to_string(),
                });
            }
            Component::CurDir | Component::Normal(_) => {}
        }
    }
    Ok(())
}

/// Every `land.person` pattern of `land` reads, or the first that does not,
/// named.
pub fn validate_land(land: &Land) -> Result<(), Error> {
    for text in &land.person {
        land_pattern(text).map_err(|reason| Error::LandPattern {
            pattern: text.clone(),
            reason,
        })?;
    }
    Ok(())
}

/// One `land.person` pattern, read by `land_pattern`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandPattern {
    segments: Vec<LandSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LandSegment {
    /// `**`: any number of whole segments.
    Any,
    /// A segment where `*` matches any characters but `/`.
    Glob(String),
}

/// Characters other glob dialects give a meaning this one does not have.
const NOT_SPECIAL: [char; 6] = ['?', '[', ']', '{', '}', '\\'];

/// The pattern `text` writes, or why it is not one.
pub fn land_pattern(text: &str) -> Result<LandPattern, String> {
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
                if segments.last() != Some(&LandSegment::Any) {
                    segments.push(LandSegment::Any);
                }
            }
            _ if segment.contains("**") => {
                return Err("uses ** inside a segment: it stands alone between slashes".into());
            }
            _ => segments.push(LandSegment::Glob(segment.to_string())),
        }
    }
    Ok(LandPattern { segments })
}

impl LandPattern {
    /// Whether `path` (from the repository's root, `/`-separated) is one the
    /// pattern matches, or is under one: whether the pattern matches some
    /// leading run of the path's parts. Worked out one segment at a time
    /// against every part at once, so each glob is tried on each part at
    /// most once, however many `**` the pattern has.
    pub fn covers(&self, path: &str) -> bool {
        let parts = path.split('/').collect::<Vec<_>>();
        // `reached[j]`: the segments read so far match the first `j` parts.
        let mut reached = vec![false; parts.len() + 1];
        reached[0] = true;
        for segment in &self.segments {
            match segment {
                // Any number of whole parts: every place from one reached on.
                LandSegment::Any => {
                    let mut any = false;
                    for at in &mut reached {
                        any |= *at;
                        *at = any;
                    }
                }
                // One part the glob matches, after a place reached. Last
                // place first, so `reached[j - 1]` is still the one before.
                LandSegment::Glob(glob) => {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_v1_contract() {
        let mut pipeline = Pipeline::new();
        let _ = pipeline
            .task("test")
            .run("cargo test")
            .inputs(&["src/lib.rs"]);
        let value = serde_json::to_value(pipeline.contract).unwrap();
        assert_eq!(value["schema"], "sykli-contract.v1");
        assert_eq!(value["tasks"][0]["name"], "test");
        assert!(value["tasks"][0].get("outputs").is_none());
        // A contract without `land` is written as before it existed.
        assert!(value.get("land").is_none());
    }

    fn contract(land: &str) -> Result<Contract, String> {
        serde_json::from_str(&format!(
            r#"{{"schema":"sykli-contract.v1","tasks":[],"land":{land}}}"#
        ))
        .map_err(|error| error.to_string())
    }

    #[test]
    fn land_is_read_with_its_defaults() {
        let none: Contract =
            serde_json::from_str(r#"{"schema":"sykli-contract.v1","tasks":[]}"#).unwrap();
        assert_eq!(none.land, None);
        assert_eq!(contract("{}").unwrap().land, Some(Land::default()));
        assert_eq!(Land::default().review, Review::Required);
        let declared = contract(r#"{"review":"off","person":["AGENTS.md",".github/**"]}"#)
            .unwrap()
            .land
            .unwrap();
        assert_eq!(declared.review, Review::Off);
        assert_eq!(declared.person, ["AGENTS.md", ".github/**"]);
    }

    #[test]
    fn a_land_it_cannot_read_is_an_error_that_names_land() {
        for (land, said) in [
            (r#"{"reviews":"off"}"#, "unknown field `reviews`"),
            (r#"{"review":"maybe"}"#, "unknown variant `maybe`"),
            (r#"{"review":"Required"}"#, "unknown variant `Required`"),
            (r#"{"person":"AGENTS.md"}"#, "invalid type"),
            ("null", "land must be an object"),
            ("[]", "land must be an object"),
            ("true", "land must be an object"),
        ] {
            let error = contract(land)
                .err()
                .unwrap_or_else(|| panic!("{land} was read"));
            assert!(error.contains("land"), "{land}: {error}");
            assert!(error.contains(said), "{land}: {error}");
        }
    }

    /// A pattern with many `**` is matched against a deep path segment by
    /// segment: each of its globs is tried on each of the path's parts at
    /// most once, never once for every way the `**` could split the path,
    /// which took 19 s for an 81-part path in `sykli status`.
    #[test]
    fn many_double_stars_cost_at_most_globs_times_parts() {
        let pattern = land_pattern("**/a/**/a/**/a/**/a/**/a/**/b").unwrap();
        let globs = pattern
            .segments
            .iter()
            .filter(|segment| matches!(segment, LandSegment::Glob(_)))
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
    fn covers_plainly(pattern: &LandPattern, path: &str) -> bool {
        fn matches(pattern: &[LandSegment], path: &[&str]) -> bool {
            match pattern.split_first() {
                None => path.is_empty(),
                Some((LandSegment::Any, rest)) => {
                    (0..=path.len()).any(|skip| matches(rest, &path[skip..]))
                }
                Some((LandSegment::Glob(glob), rest)) => {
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
            let pattern = land_pattern(&text).unwrap_or_else(|error| panic!("{text}: {error}"));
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
}
