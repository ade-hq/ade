//! What a commit and a folder are judged by, for the readers that hold no task (strictness.md 3).

use std::collections::{HashMap, hash_map::Entry};

use super::{Link, Steps};
use crate::{
    store::{Store, StoreError},
    wire::tasks::{TaskCiChecks, TaskPolicy, TaskTarget},
};

/// An open task that offers a commit.
pub(crate) struct Offer {
    pub(crate) project: String,
    pub(crate) head: String,
    pub(crate) parent: Option<String>,
    pub(crate) own: Link,
}

/// The commits that open tasks offer. Each project's steps are read once.
pub(crate) struct Commits<'a> {
    store: &'a Store,
    steps: HashMap<String, Option<Steps>>,
    offers: HashMap<(String, String), Vec<Offer>>,
}

impl<'a> Commits<'a> {
    pub(crate) fn all(store: &'a Store) -> Result<Self, StoreError> {
        Ok(Self::of(store, store.task_offers(None)?))
    }

    pub(crate) fn one(store: &'a Store, project: &str, head: &str) -> Result<Self, StoreError> {
        Ok(Self::of(store, store.task_offers(Some((project, head)))?))
    }

    fn of(store: &'a Store, offered: Vec<Offer>) -> Self {
        let mut offers = HashMap::<_, Vec<_>>::new();
        for offer in offered {
            let commit = (offer.project.clone(), offer.head.clone());
            offers.entry(commit).or_default().push(offer);
        }
        Self {
            store,
            steps: HashMap::new(),
            offers,
        }
    }

    /// The project's policy as the person set it, without a step.
    pub(crate) fn policy(&mut self, project: &str) -> Result<Option<&TaskPolicy>, StoreError> {
        Ok(steps(&mut self.steps, self.store, project)?.map(Steps::policy))
    }

    /// The checks a commit has to pass before a merge, by the strictest task that offers it. None
    /// as long as the project has no policy.
    pub(crate) fn merge_checks(
        &mut self,
        project: &str,
        head: &str,
    ) -> Result<Option<TaskCiChecks>, StoreError> {
        let Some(steps) = steps(&mut self.steps, self.store, project)? else {
            return Ok(None);
        };
        let commit = (project.to_owned(), head.to_owned());
        let mut asked = Vec::new();
        for offer in self.offers.get(&commit).into_iter().flatten() {
            let judged = steps.under(self.store, offer.parent.as_deref(), offer.own.clone())?;
            asked.push(judged.policy.ci);
        }
        if asked.is_empty() {
            // Nobody offers it yet, so whoever waits for it gets what any task could ask for.
            asked.push(steps.policy().ci.clone());
            asked.push(steps.in_force(vec![Link::default()])?.policy.ci);
        }
        Ok(Some(strictest(asked)))
    }

    /// Where the open tasks that offer a commit are merged.
    pub(crate) fn targets(
        &mut self,
        project: &str,
        head: &str,
    ) -> Result<Vec<TaskTarget>, StoreError> {
        let Some(steps) = steps(&mut self.steps, self.store, project)? else {
            return Ok(Vec::new());
        };
        let commit = (project.to_owned(), head.to_owned());
        (self.offers.get(&commit).into_iter().flatten())
            .map(|offer| {
                let judged = steps.under(self.store, offer.parent.as_deref(), offer.own.clone())?;
                Ok(judged.policy.target)
            })
            .collect()
    }
}

fn steps<'s>(
    known: &'s mut HashMap<String, Option<Steps>>,
    store: &Store,
    project: &str,
) -> Result<Option<&'s Steps>, StoreError> {
    let steps = match known.entry(project.into()) {
        Entry::Occupied(known) => known.into_mut(),
        Entry::Vacant(new) => new.insert(Steps::load(store, project)?),
    };
    Ok(steps.as_ref())
}

/// A task asks for the project's own checks, for all where a step adds them, or for none. So the
/// first that asks for any is the strictest.
pub(crate) fn strictest(asked: impl IntoIterator<Item = TaskCiChecks>) -> TaskCiChecks {
    asked
        .into_iter()
        .find(|checks| *checks != TaskCiChecks::None)
        .unwrap_or(TaskCiChecks::None)
}

/// Where the work of a folder is merged: where its latest open task is, else where the policy
/// says. None as long as the project has no policy.
pub(crate) fn folder_target(
    store: &Store,
    project: &str,
    worktree: &str,
) -> Result<Option<TaskTarget>, StoreError> {
    let Some(steps) = Steps::load(store, project)? else {
        return Ok(None);
    };
    let (parent, own) = store.folder_task(worktree)?.unwrap_or_default();
    let judged = steps.under(store, parent.as_deref(), own)?;
    Ok(Some(judged.policy.target))
}
