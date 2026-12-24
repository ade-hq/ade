//! Red probe only, never merged: a case names the part that is missing in its own project.
use std::{collections::BTreeSet, sync::Mutex};

static MISSING: Mutex<BTreeSet<(String, String)>> = Mutex::new(BTreeSet::new());

pub(crate) fn missing(part: &str, id: &str) -> bool {
    MISSING
        .lock()
        .unwrap()
        .contains(&(part.to_owned(), id.to_owned()))
}

#[cfg(test)]
pub(crate) fn remove(part: &str, id: &str) {
    MISSING
        .lock()
        .unwrap()
        .insert((part.to_owned(), id.to_owned()));
}
