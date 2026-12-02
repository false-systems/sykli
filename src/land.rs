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
    /// pattern matches, or is under one.
    pub(crate) fn covers(&self, path: &str) -> bool {
        let parts = path.split('/').collect::<Vec<_>>();
        (1..=parts.len()).any(|leading| matches(&self.segments, &parts[..leading]))
    }
}

/// Whether the segments match the path's parts exactly.
fn matches(pattern: &[Segment], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((Segment::Any, rest)) => (0..=path.len()).any(|skip| matches(rest, &path[skip..])),
        Some((Segment::Glob(glob), rest)) => path.split_first().is_some_and(|(first, tail)| {
            wildcard(glob.as_bytes(), first.as_bytes()) && matches(rest, tail)
        }),
    }
}

/// Whether `text` (one segment) matches `glob`, where `*` matches any run of
/// bytes and every other byte itself.
fn wildcard(glob: &[u8], text: &[u8]) -> bool {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waits {
    pub(crate) paths: Vec<String>,
    pub(crate) workflow: bool,
}

/// What a push to a gated branch needs besides its proof, in the order the
/// hook asks for it: a review, then a person's approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Needs {
    pub(crate) review: bool,
    pub(crate) person: Option<Waits>,
}

/// The landing workflow of the tip a push replaces, as the push is judged
/// against it.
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
}
