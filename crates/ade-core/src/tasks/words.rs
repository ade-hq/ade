//! The person's own words of a task and of every task above it (strictness.md 5). A PM keeps them
//! on its own task, the lead splits it, and the worker would read only the lead's shorter version.

use std::collections::HashSet;

use super::TaskFault;
use crate::{
    ipc::internal,
    store::{Store, tasks::TaskRecord},
    strictness::text,
    wire::tasks::{TaskRef, TaskWords},
};

/// The most characters of them in a brief. `ade task show` prints all.
const IN_BRIEF: usize = 12_000;

struct Said {
    text: String,
    above: bool,
}

/// The words for the brief of `task`, or none when nobody kept any.
pub(crate) fn in_brief(store: &Store, task: &TaskRecord) -> Result<Option<String>, TaskFault> {
    let said = said(store, task)?;
    let sizes: Vec<_> = said.iter().map(|said| said.text.chars().count()).collect();
    let newest = newest(&sizes);
    let Some(first) = said.first() else {
        return Ok(None);
    };
    let entries: Vec<_> = std::iter::once(first).chain(&said[newest..]).collect();
    Ok(Some(text::words(
        &task.summary.key,
        &entries
            .iter()
            .map(|said| said.text.as_str())
            .collect::<Vec<_>>(),
        entries.iter().any(|said| said.above),
        newest.saturating_sub(1),
    )))
}

/// Where the newest entries that fit beside the first one begin.
fn newest(sizes: &[usize]) -> usize {
    let Some((first, later)) = sizes.split_first() else {
        return 0;
    };
    let mut room = IN_BRIEF.saturating_sub(*first);
    let fitting = later
        .iter()
        .rev()
        .take_while(|size| match room.checked_sub(**size) {
            Some(left) => {
                room = left;
                true
            }
            None => false,
        })
        .count();
    sizes.len() - fitting
}

/// Every entry once, the oldest first. An entry without its time keeps its place behind the one
/// before it, with the tasks above coming first.
fn said(store: &Store, task: &TaskRecord) -> Result<Vec<Said>, TaskFault> {
    let mut chain = vec![(task.words.clone(), false)];
    let mut met = HashSet::from([task.summary.id.clone()]);
    let mut link = task.summary.parent_id.clone();
    while let Some(id) = link.filter(|id| met.insert(id.clone())) {
        let above = store
            .task(&TaskRef::Id { task_id: id })
            .map_err(|_| internal())?
            .ok_or_else(internal)?;
        chain.push((above.words, true));
        link = above.summary.parent_id;
    }
    let mut last = None;
    let mut entries = Vec::new();
    for (words, above) in chain.into_iter().rev() {
        for TaskWords { text, said_at, .. } in words {
            last = said_at.or(last);
            entries.push((last.clone(), Said { text, above }));
        }
    }
    // Times are UTC with milliseconds, so they sort as text.
    entries.sort_by(|(one, _), (other, _)| one.cmp(other));
    let mut known = HashSet::new();
    Ok(entries
        .into_iter()
        .map(|(_, said)| said)
        .filter(|said| known.insert(said.text.clone()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::newest;

    #[test]
    fn the_newest_entries_that_fit_beside_the_first_begin_here() {
        for (sizes, begins) in [
            (vec![], 0),
            (vec![4], 1),
            (vec![4_000, 4_000, 4_000], 1),
            (vec![4_000, 1, 4_000, 4_000, 1], 3),
            // One long entry ends the list: the ones before it would stand without it.
            (vec![1, 1, 12_000, 5], 3),
            (vec![12_000, 1], 2),
        ] {
            assert_eq!(newest(&sizes), begins, "{sizes:?}");
        }
    }
}
