//! A selection narrows execution, never the identity of the pinned contract.
use std::borrow::Cow;
use std::collections::HashSet;
use sykli::Contract;

/// Take prerequisites only after propagating changes downstream. Reversing
/// the order would rerun every sibling sharing a prerequisite.
pub(super) fn include_dependencies(
    contract: &Contract,
    levels: &[Vec<usize>],
    affected: &[String],
) -> Vec<String> {
    let mut needed: HashSet<_> = affected.iter().map(String::as_str).collect();
    for &index in levels.iter().rev().flatten() {
        let task = &contract.tasks[index];
        if needed.contains(task.name.as_str()) {
            needed.extend(task.after.iter().map(String::as_str));
        }
    }
    contract
        .tasks
        .iter()
        .filter(|task| needed.contains(task.name.as_str()))
        .map(|task| task.name.clone())
        .collect()
}

/// Journal and receipt names must describe an ordered, dependency-closed
/// subset. An empty subset is valid, but even a full selection stays partial.
pub(super) fn project<'a>(
    contract: &'a Contract,
    selected: Option<&[String]>,
) -> Result<Cow<'a, Contract>, String> {
    let Some(names) = selected else {
        return Ok(Cow::Borrowed(contract));
    };
    let mut subset = contract.clone();
    let keep: HashSet<_> = names.iter().collect();
    subset.tasks.retain(|task| keep.contains(&task.name));
    if !subset.tasks.iter().map(|task| &task.name).eq(names)
        || subset
            .tasks
            .iter()
            .flat_map(|task| &task.after)
            .any(|dep| !keep.contains(dep))
    {
        return Err(
            "invalid task selection: expected declared tasks in order with their prerequisites"
                .into(),
        );
    }
    Ok(Cow::Owned(subset))
}
