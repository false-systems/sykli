//! Rust emitter for `sykli-contract.v1` execution graphs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Deserialize, Serialize)]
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

#[derive(Deserialize, Serialize)]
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
}
