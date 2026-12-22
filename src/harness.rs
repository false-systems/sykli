//! harness.v1 profiles: what a harness is, declared as data instead of a
//! closed table in code. Shape: false-brain `agent-tooling/contracts/harness.v1.md`;
//! rationale and discovery rules: `agent-tooling/harness-contract.md`.
//!
//! Sykli reads the `review` facet only — which harnesses may be started as a
//! reviewer, and the trailer markers that name one as a change's author. The
//! `launch`, `instructions` and `trace` facets are other tools' data: a
//! profile carrying them loads here unchanged, and they mean nothing to sykli.
//!
//! Discovery merges by `name`, most specific wins, and shares the paths
//! Toimija defines (one profile feeds every tool):
//!
//! 1. **Built-in** — the profiles this crate ships as data files
//!    (`src/harnesses/*.yaml`, compiled in with `include_str!`).
//! 2. **Global** — `$XDG_CONFIG_HOME/toimija/harnesses/*.yaml` (or
//!    `~/.config/toimija/harnesses/`).
//! 3. **Repository** — `.toimija/harnesses/*.yaml`.
//!
//! A profile that fails validation fails at load, named. A harness no
//! profile names is never picked as a reviewer; its authorship is unknown.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The schema literal every profile declares.
pub const SCHEMA: &str = "harness.v1";

/// Where a profile came from; the merge order is Builtin < Global < Repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Builtin,
    Global,
    Repository,
}

/// One harness.v1 profile. Facets other than `review` are ignored here.
#[derive(Debug, Clone, Deserialize)]
pub struct HarnessProfile {
    pub schema: String,
    pub name: String,
    #[allow(dead_code)]
    pub display: Option<String>,
    pub review: Option<ReviewFacet>,
}

/// The `review` facet: may sykli start this harness as a reviewer, and the
/// trailer markers that name it as a change's author.
#[derive(Debug, Clone, Deserialize)]
pub struct ReviewFacet {
    /// Whether `sykli review` may start this harness as a reviewer.
    pub can: bool,
    /// A named reviewer invocation, for a harness whose argv is not derivable
    /// from its name. Sykli honours the built-in codex and claude shapes only;
    /// a non-builtin declaration naming one is reported at load.
    #[allow(dead_code)]
    pub adapter: Option<String>,
    /// Co-Authored-By trailer markers that name this harness as an author
    /// (`claude`, `anthropic`; `codex`, `openai`), matched case-insensitively.
    #[serde(default)]
    pub authorship: Vec<String>,
}

#[derive(Debug, Clone)]
struct SourcedProfile {
    profile: HarnessProfile,
    /// Kept for the merge-order record; sykli's review facet does not read it
    /// (there is no built-in special case to disable, unlike toimija's).
    #[allow(dead_code)]
    origin: Origin,
}

/// The merged profiles a command resolves harnesses against.
#[derive(Debug, Clone)]
pub struct Harnesses {
    by_name: BTreeMap<String, SourcedProfile>,
}

/// The built-in profiles, as data files compiled into the crate. The order
/// is the order reviewers are tried: codex first, as the former enum did.
const BUILTIN: &[(&str, &str)] = &[
    ("codex", include_str!("harnesses/codex.yaml")),
    ("claude", include_str!("harnesses/claude.yaml")),
    ("gemini", include_str!("harnesses/gemini.yaml")),
    ("pi", include_str!("harnesses/pi.yaml")),
    ("opencode", include_str!("harnesses/opencode.yaml")),
    ("vibe", include_str!("harnesses/vibe.yaml")),
];

impl Harnesses {
    /// Load built-in, global and repository profiles and merge them.
    /// `repo_root` is `None` outside a Git repository, where only built-in
    /// and global profiles apply.
    pub fn load(repo_root: Option<&Path>) -> Result<Self, String> {
        let global = global_dir();
        let repository = repo_root.map(|root| root.join(".toimija/harnesses"));
        Self::merge(global.as_deref(), repository.as_deref())
    }

    fn merge(global_dir: Option<&Path>, repository_dir: Option<&Path>) -> Result<Self, String> {
        let mut harnesses = Self {
            by_name: BTreeMap::new(),
        };
        for (name, text) in BUILTIN {
            let profile = parse_profile(text, &builtin_path(name))?;
            harnesses.insert(profile, Origin::Builtin);
        }
        if let Some(dir) = global_dir {
            harnesses.read_dir(dir, Origin::Global)?;
        }
        if let Some(dir) = repository_dir {
            harnesses.read_dir(dir, Origin::Repository)?;
        }
        Ok(harnesses)
    }

    fn read_dir(&mut self, dir: &Path, origin: Origin) -> Result<(), String> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "cannot read profile directory {}: {error}",
                    dir.display()
                ));
            }
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                matches!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("yaml" | "yml")
                )
            })
            .collect();
        files.sort();
        let mut seen: BTreeMap<String, PathBuf> = BTreeMap::new();
        for file in files {
            let text = fs::read_to_string(&file)
                .map_err(|error| format!("cannot read profile {}: {error}", file.display()))?;
            let profile = parse_profile(&text, &file)?;
            if let Some(first) = seen.get(&profile.name) {
                return Err(format!(
                    "two profiles name `{}` in one directory ({} and {}); merge by name needs one",
                    profile.name,
                    first.display(),
                    file.display()
                ));
            }
            seen.insert(profile.name.clone(), file.clone());
            self.insert(profile, origin);
        }
        Ok(())
    }

    fn insert(&mut self, profile: HarnessProfile, origin: Origin) {
        self.by_name
            .insert(profile.name.clone(), SourcedProfile { profile, origin });
    }

    /// The harness names sykli may start as a reviewer, in the order they are
    /// tried: the built-in profiles in their declared order (codex first),
    /// then any non-builtin reviewer in name order.
    pub fn reviewers(&self) -> Vec<String> {
        let mut names: Vec<String> = BUILTIN
            .iter()
            .map(|(name, _)| (*name).to_string())
            .filter(|name| self.can_review(name))
            .collect();
        for name in self.by_name.keys() {
            if !BUILTIN.iter().any(|(builtin, _)| builtin == name) && self.can_review(name) {
                names.push(name.clone());
            }
        }
        names
    }

    /// Whether this harness may be started as a reviewer, by basename.
    pub fn can_review(&self, program: &str) -> bool {
        self.by_name.get(basename(program)).is_some_and(|sourced| {
            sourced
                .profile
                .review
                .as_ref()
                .is_some_and(|review| review.can)
        })
    }

    /// Every (harness name, authorship markers) pair, independent of whether
    /// the harness may review: what `authors` matches a trailer against, so a
    /// change's author is known even for a harness that cannot review it.
    pub fn authorship(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.by_name.values().filter_map(|sourced| {
            let review = sourced.profile.review.as_ref()?;
            Some((sourced.profile.name.as_str(), review.authorship.as_slice()))
        })
    }

    /// Built-in profiles only, no discovery: unit tests stay hermetic.
    #[cfg(test)]
    pub fn builtin() -> Self {
        Self::merge(None, None).expect("built-in profiles validate")
    }

    /// Built-in profiles plus one parsed profile at a given origin.
    #[cfg(test)]
    pub fn with_profile(text: &str, origin: Origin) -> Self {
        let mut harnesses = Self::builtin();
        let profile = parse_profile(text, Path::new("test profile")).expect("test profile parses");
        harnesses.insert(profile, origin);
        harnesses
    }
}

/// The program's basename: profiles match by the name a CLI resolves by.
pub(crate) fn basename(program: &str) -> &str {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program)
}

fn builtin_path(name: &str) -> PathBuf {
    PathBuf::from(format!("built-in profile {name}"))
}

/// The global profile directory, shared with Toimija:
/// `$XDG_CONFIG_HOME/toimija/harnesses`, or `~/.config/toimija/harnesses`.
fn global_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(xdg).join("toimija").join("harnesses"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| {
            PathBuf::from(home)
                .join(".config")
                .join("toimija")
                .join("harnesses")
        })
}

fn parse_profile(text: &str, path: &Path) -> Result<HarnessProfile, String> {
    let profile: HarnessProfile = serde_yaml::from_str(text)
        .map_err(|error| format!("{}: does not parse: {error}", path.display()))?;
    validate(&profile, path)?;
    Ok(profile)
}

/// A profile that fails validation fails at load, named. Only what sykli
/// reads is validated; facets other tools own are carried through untouched.
fn validate(profile: &HarnessProfile, path: &Path) -> Result<(), String> {
    let invalid = |message: String| format!("{}: {message}", path.display());
    if profile.schema != SCHEMA {
        return Err(invalid(format!(
            "schema must be `{SCHEMA}`, got `{}`",
            profile.schema
        )));
    }
    validate_name(&profile.name).map_err(|why| invalid(why.to_string()))?;
    if profile.review.as_ref().is_some_and(|review| {
        review
            .authorship
            .iter()
            .any(|marker| marker.trim().is_empty())
    }) {
        return Err(invalid(
            "review.authorship markers must not be blank".to_string(),
        ));
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.trim().is_empty() {
        return Err("name is blank: profiles merge by name");
    }
    // Profiles travel between platforms, including Windows drive-relative paths.
    let drive = matches!(name.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..]);
    if drive || matches!(name, "." | "..") || name.contains(['/', '\\']) {
        return Err("name must be a program basename, not a path");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIBE: &str =
        "schema: harness.v1\nname: vibe\nreview:\n  can: true\n  authorship: [vibe, mistral]\n";

    #[test]
    fn built_in_reviewers_match_the_former_enum() {
        let harnesses = Harnesses::builtin();
        assert_eq!(
            harnesses.reviewers(),
            vec!["codex".to_string(), "claude".to_string()]
        );
        assert!(harnesses.can_review("codex"));
        assert!(harnesses.can_review("/usr/local/bin/claude"));
        assert!(!harnesses.can_review("gemini"));
        assert!(!harnesses.can_review("sh"));
    }

    #[test]
    fn authorship_markers_name_the_harness() {
        let harnesses = Harnesses::builtin();
        let pairs: BTreeMap<&str, &[String]> = harnesses.authorship().collect();
        assert_eq!(pairs["claude"], &["claude", "anthropic"]);
        assert_eq!(pairs["codex"], &["codex", "openai"]);
        // The built-in vibe profile declares authorship without reviewer
        // candidacy: a Mistral Vibe trailer names the author, and vibe is
        // still never picked.
        assert_eq!(pairs["vibe"], &["vibe", "mistral"]);
        assert!(!harnesses.can_review("vibe"));
    }

    #[test]
    fn blank_authorship_cannot_match_unrelated_commits() {
        for marker in ["", "  "] {
            let text = format!(
                "schema: harness.v1\nname: vibe\nreview: {{can: false, authorship: ['{marker}']}}\n"
            );
            let error = parse_profile(&text, Path::new("agent.yaml")).unwrap_err();
            assert!(error.contains("review.authorship"), "{error}");
        }
    }

    #[test]
    fn a_global_profile_adds_a_reviewer_from_data_alone() {
        let harnesses = Harnesses::with_profile(VIBE, Origin::Global);
        assert!(harnesses.can_review("vibe"));
        assert_eq!(
            harnesses.reviewers(),
            vec![
                "codex".to_string(),
                "claude".to_string(),
                "vibe".to_string()
            ]
        );
    }

    #[test]
    fn profile_names_are_program_basenames() {
        for name in [
            "bin/vibe",
            "/bin/vibe",
            "vibe/",
            ".",
            "..",
            r"bin\vibe",
            "C:vibe",
        ] {
            let text = format!("schema: harness.v1\nname: '{name}'\n");
            let error = parse_profile(&text, Path::new("agent.yaml")).unwrap_err();
            assert!(error.to_string().contains("name"), "{error}");
        }
    }

    #[test]
    fn a_profile_that_fails_validation_fails_at_load() {
        let bad = "schema: harness.v2\nname: vibe\n";
        let error = parse_profile(bad, Path::new("bad.yaml")).unwrap_err();
        assert!(error.contains("schema"), "{error}");
        let blank = "schema: harness.v1\nname: ''\n";
        let error = parse_profile(blank, Path::new("blank.yaml")).unwrap_err();
        assert!(error.contains("name"), "{error}");
    }

    /// The golden fixture of the contract, vendored from false-brain
    /// `agent-tooling/contracts/harness.v1.fixture.json`. Sykli's reader must
    /// load it and read its `review` facet: `vibe` declares `can: false`, so
    /// sykli never starts it as a reviewer, though its authorship markers
    /// name it as an author.
    #[test]
    fn the_golden_fixture_loads_and_delivers() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join("harness.v1.fixture.json");
        let text = fs::read_to_string(&path).unwrap();
        // Through the production reader (serde_yaml), not a JSON-only parse.
        let profile = parse_profile(&text, &path).unwrap();
        assert_eq!(profile.name, "vibe");
        let review = profile.review.as_ref().unwrap();
        assert!(!review.can);
        assert_eq!(review.adapter, None);
        assert_eq!(
            review.authorship,
            ["vibe".to_string(), "mistral".to_string()]
        );

        let mut harnesses = Harnesses::builtin();
        harnesses.insert(profile, Origin::Repository);
        // `can: false` keeps vibe out of the reviewers, but its authorship
        // markers still name it as an author.
        assert!(!harnesses.can_review("vibe"));
        assert_eq!(
            harnesses
                .authorship()
                .find(|(name, _)| *name == "vibe")
                .map(|(_, markers)| markers),
            Some(&["vibe".to_string(), "mistral".to_string()][..])
        );
    }
}
