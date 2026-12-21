//! Vendored sdlc.v1 policy. Shape validation precedes this direction and
//! producer check. Neither permission nor an event establishes evidence.
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Dictionary {
    namespace: String,
    events: BTreeMap<String, Vec<String>>,
    rows: Vec<[String; 4]>,
    #[cfg(test)]
    deny: Vec<[String; 4]>,
}

fn dictionary() -> Option<&'static Dictionary> {
    static TABLE: OnceLock<Option<Dictionary>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            serde_json::from_str(include_str!("../../vendor/sdlc.v1/sdlc.v1.json")).ok()
        })
        .as_ref()
}

pub(super) fn recognizes(source: &str, kind: &str) -> bool {
    dictionary()
        .and_then(|d| d.events.get(source))
        .is_some_and(|events| events.iter().any(|e| e == kind))
}

/// Check the namespaced endpoints and producer of an already well-formed
/// fact. The caller must independently verify the evidence and local IDs.
pub(super) fn permits(
    source: &str,
    subject: (&str, &str),
    relation: (&str, &str),
    object: (&str, &str),
) -> bool {
    let Some(table) = dictionary() else {
        return false;
    };
    let ns = table.namespace.as_str();
    ns == "sdlc.v1"
        && [subject.0, relation.0, object.0] == [ns; 3]
        && source == super::product().as_str()
        && super::authority()
            .iter()
            .any(|r| r.namespace == ns && r.name == relation.1)
        && table
            .rows
            .iter()
            .any(|[s, r, o, p]| s == subject.1 && r == relation.1 && o == object.1 && p == source)
}

/// A writer cannot borrow another tool's identity. Refuse an inconsistent
/// local policy instead of producing evidence under a mismatched dictionary.
pub(super) fn writer(source: &str, kind: &str) -> bool {
    let Some(table) = dictionary() else {
        return false;
    };
    let ns = table.namespace.as_str();
    source == super::product().as_str()
        && recognizes(source, kind)
        && table
            .rows
            .iter()
            .filter(|row| row[3] == source)
            .all(|[s, r, o, p]| permits(p, (ns, s), (ns, r), (ns, o)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directed_rows_require_the_local_producer_and_namespace() {
        let table = dictionary().unwrap();
        let product = super::super::product();
        let me = product.as_str();
        let ns = "sdlc.v1";
        assert_eq!(table.namespace, ns);
        for [s, r, o, p] in &table.rows {
            let yes = p == me;
            assert_eq!(
                permits(p, (ns, s), (ns, r), (ns, o)),
                yes,
                "{s} {r} {o} by {p}"
            );
            assert_eq!(
                permits(me, (ns, s), (ns, r), (ns, o)),
                yes,
                "{s} {r} {o} by {me}"
            );
            if s != o {
                assert!(!permits(p, (ns, o), (ns, r), (ns, s)));
            }
            assert!(!permits(p, ("other", s), (ns, r), (ns, o)));
            assert!(!permits(p, (ns, s), ("other", r), (ns, o)));
            assert!(!permits(p, (ns, s), (ns, r), ("other", o)));
        }
        for [s, r, o, p] in &table.deny {
            assert!(!permits(p, (ns, s), (ns, r), (ns, o)), "{s} {r} {o} by {p}");
        }
        for allowed in super::super::authority() {
            assert!(
                table
                    .rows
                    .iter()
                    .any(|[_, r, _, p]| p == me && r == &allowed.name)
            );
        }
        assert!(table.events.contains_key(me));
        for (p, events) in &table.events {
            for event in events {
                assert_eq!(writer(p, event), p == me);
            }
        }
        assert!(!writer(me, "unlisted.event"));
    }
}
