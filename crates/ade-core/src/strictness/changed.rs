//! What a role at work hears when its step changes (strictness.md 5).

use serde::{Deserialize, Serialize};

use super::{
    InForce, Steps,
    text::{self, Reader, Told},
    told,
};
use crate::{
    store::{Change, Millis, Store, StoreError},
    wire::{
        agents::AdapterRole,
        control::ControlSet,
        strictness::{StrictnessSource, StrictnessStep, StrictnessValues},
        tasks::{TaskHolder, TaskRef},
    },
};

/// The step that a role last heard of, for its folder or for one task. Its unread notice keeps it,
/// so that a newer change can still say what it was.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Heard {
    /// None: the folder.
    task: Option<String>,
    step: Option<(StrictnessStep, StrictnessValues)>,
    /// The place that the person pressed for, as the notice names it.
    place: Option<String>,
}

impl Heard {
    fn of(task: Option<String>, judged: &InForce) -> Self {
        let step = judged.step.as_ref().map(|step| (step.step, step.values));
        Self {
            task,
            step,
            place: None,
        }
    }

    fn name(&self) -> Option<StrictnessStep> {
        self.step.map(|(name, _)| name)
    }

    fn asks_the_same(&self, other: &Self) -> bool {
        self.step.map(|(_, values)| values) == other.step.map(|(_, values)| values)
    }
}

/// One thing a role does, and the step it goes by there.
struct Work {
    /// The key of its task.
    key: Option<String>,
    heard: Heard,
    reader: Reader,
    judged: InForce,
    critical_apart: bool,
}

/// The project, or the branch, that the person chose a step for.
struct Pressed<'a>(Option<&'a str>);

impl Pressed<'_> {
    fn gives(&self, judged: &InForce) -> bool {
        match judged.step.as_ref().map(|step| step.source) {
            Some(StrictnessSource::Project) => self.0.is_none(),
            Some(StrictnessSource::Branch) => self.0 == Some(judged.branch.as_str()),
            _ => false,
        }
    }
}

/// Each role with a live generation, by its id.
type AtWork = Vec<(String, Vec<Work>)>;

/// What the roles at work in a project go by before a change.
pub(crate) struct Before<'a> {
    project: &'a str,
    pressed: Option<Pressed<'a>>,
    roles: AtWork,
}

/// None: the changes move no step that a role goes by or still has to read of, or nobody has read
/// the project's policy yet.
pub(crate) fn before<'a>(
    store: &Store,
    changes: &[Change<'a>],
) -> Result<Option<Before<'a>>, StoreError> {
    let mut project = changes.iter().find_map(moves_steps_of);
    // Only an unread notice can still speak of work that is gone.
    if project.is_none()
        && let Some(of_work) = changes.iter().find_map(moves_work_of)
        && !store.unread_step_changes(of_work)?.is_empty()
    {
        project = Some(of_work);
    }
    let Some(project) = project else {
        return Ok(None);
    };
    let pressed = changes.iter().find_map(|change| match change {
        Change::SetStrictness { branch, .. } => Some(Pressed(*branch)),
        _ => None,
    });
    Ok(at_work(store, project)?.map(|roles| Before {
        project,
        pressed,
        roles,
    }))
}

fn moves_steps_of<'a>(change: &Change<'a>) -> Option<&'a str> {
    match change {
        Change::SetStrictness { project, .. }
        | Change::BranchGone { project, .. }
        | Change::PutTaskPolicy(project, _) => Some(*project),
        Change::UpdateTask(task, entry) => {
            let mut fields = entry.data.fields.iter().flatten();
            fields
                .any(|field| {
                    matches!(
                        field.as_str(),
                        "target" | "kind" | "parent_id" | "max_review_rounds" | "strictness"
                    )
                })
                .then_some(task.summary.project_id.as_str())
        }
        _ => None,
    }
}

/// The changes by which a role takes a task or is rid of it.
fn moves_work_of<'a>(change: &Change<'a>) -> Option<&'a str> {
    match change {
        Change::InsertTask(task, ..) | Change::MutateTask(task, _) => {
            Some(task.summary.project_id.as_str())
        }
        _ => None,
    }
}

/// None as long as the project has no policy.
fn at_work(store: &Store, project: &str) -> Result<Option<AtWork>, StoreError> {
    let Some(steps) = Steps::load(store, project)? else {
        return Ok(None);
    };
    work_by_role(store, project, &steps, &Default::default()).map(Some)
}

fn work_by_role(
    store: &Store,
    project: &str,
    steps: &Steps,
    drained: &std::collections::HashSet<&str>,
) -> Result<AtWork, StoreError> {
    let mut roles = Vec::new();
    for role in store.roles(Some(project), false)? {
        let live = store
            .live_generation(&role.id)?
            .map(|(terminal, _)| terminal);
        let terminal = live.as_deref().or_else(|| {
            role.terminal_id
                .as_deref()
                .filter(|terminal| drained.contains(terminal))
        });
        if let Some(terminal) = terminal {
            let row = store.terminal(terminal)?;
            let worktree = row.and_then(|row| row.worktree_id);
            let work = work(store, steps, &role, worktree.as_deref())?;
            roles.push((role.id, work));
        }
    }
    Ok(roles)
}

/// Queue the upgrade notice before recovery resumes these roles. The normal unread
/// notice is replaced in place if a startup was interrupted before recording completion.
pub(crate) fn presets_upgraded(
    store: &Store,
    paths: &dyn ade_platform::Paths,
    at: Millis,
) -> Result<(), StoreError> {
    use crate::lan::records;
    let path = paths.dirs().state.join("strictness-presets-v2.json");
    let installation = store.installation_id().to_string();
    if records::read::<String>(&path)
        .map_err(|_| StoreError::InvalidData("strictness upgrade marker"))?
        .as_deref()
        == Some(installation.as_str())
    {
        return Ok(());
    }
    let drains = store.drains()?;
    let drained = drains
        .keys()
        .map(|(terminal, _)| terminal.as_str())
        .collect();
    for project in store.projects(false)? {
        let Some(previous) = Steps::load(store, &project.id)? else {
            continue;
        };
        let previous = previous.previous_presets();
        let roles = work_by_role(store, &project.id, &previous, &drained)?;
        let Some(now) = Steps::load(store, &project.id)? else {
            continue;
        };
        Before {
            project: &project.id,
            pressed: None,
            roles,
        }
        .tell_roles(store, work_by_role(store, &project.id, &now, &drained)?, at)?;
    }
    records::save_json(paths, &path, &installation)
        .map_err(|_| StoreError::InvalidData("write strictness upgrade marker"))
}

/// The folder first, then the tasks.
fn work(
    store: &Store,
    steps: &Steps,
    role: &AdapterRole,
    worktree: Option<&str>,
) -> Result<Vec<Work>, StoreError> {
    let project = &role.project_id;
    let judged = |key, task, reader, judged: InForce| {
        Ok::<_, StoreError>(Work {
            key,
            heard: Heard::of(task, &judged),
            reader,
            critical_apart: matches!(reader, Reader::Pm | Reader::Lead)
                && steps.critical_apart(store, project, &judged)?,
            judged,
        })
    };
    let holder = TaskHolder::Role {
        role_id: role.id.clone(),
    };
    let mut held = store.task_grant_targets(project, &holder)?;
    // A PM can plan a task and lead it.
    held.dedup_by(|a, b| a.0 == b.0);
    let mut all = Vec::with_capacity(held.len() + 1);
    let set = role.control.as_ref().map_or_else(
        || ControlSet::for_owner_key(&role.key),
        |control| control.set,
    );
    if let Some(reader) = told::folder_reader(set)
        && (set != ControlSet::Worker || held.is_empty())
    {
        let folder = told::folder(store, steps, worktree)?;
        all.push(judged(None, None, reader, folder)?);
    }
    for (id, purpose) in held {
        let task = store.task(&TaskRef::Id { task_id: id })?;
        let task = task.ok_or(StoreError::InvalidData("the task of an assignment"))?;
        let mut of_task = steps.of(store, &task)?;
        if let Some(max) = task.max_review_rounds
            && let Some(step) = &mut of_task.step
        {
            step.values.rounds = max;
        }
        let summary = task.summary;
        let reader = told::task_reader(purpose);
        all.push(judged(
            Some(summary.key),
            Some(summary.id),
            reader,
            of_task,
        )?);
    }
    Ok(all)
}

impl Before<'_> {
    /// Stores the notice of each role whose own step is another one now, in the transaction of the
    /// change. An unread one speaks only of the work that the role has now.
    pub(crate) fn tell(&self, store: &Store, at: Millis) -> Result<(), StoreError> {
        self.tell_roles(store, at_work(store, self.project)?.unwrap_or_default(), at)
    }

    fn tell_roles(&self, store: &Store, roles: AtWork, at: Millis) -> Result<(), StoreError> {
        for (role, now) in roles {
            let earlier = self.roles.iter().find(|(id, _)| *id == role);
            let earlier = earlier.map_or(&[][..], |(_, work)| work.as_slice());
            let stays = |now: &Work| {
                let earlier = same_work(earlier, now);
                earlier.is_some_and(|earlier| earlier.heard.asks_the_same(&now.heard))
            };
            if now.len() == earlier.len() && now.iter().all(stays) {
                continue;
            }
            let (unread, last) = store.unread_step_change(&role)?.unzip();
            let (text, was) = self.notice(earlier, &now, &last.unwrap_or_default());
            if !was.is_empty() {
                store.put_step_change(self.project, &role, unread, &was, &text, at)?;
            } else if let Some(unread) = unread {
                // It is back at the step it last heard of, or that work is not its own any more.
                store.close_step_change(&unread, at)?;
            }
        }
        Ok(())
    }

    /// The text, and what the role last heard of each thing the text is about. `last`: the same
    /// from the notice that it has not read yet.
    fn notice(&self, earlier: &[Work], now: &[Work], last: &[Heard]) -> (String, Vec<Heard>) {
        let mut parts: Vec<(Vec<&str>, String)> = Vec::new();
        let mut was = Vec::new();
        for work in now {
            let earlier = same_work(earlier, work);
            let last = last.iter().find(|last| last.task == work.heard.task);
            let Some(last) = last.or(earlier.map(|earlier| &earlier.heard)) else {
                continue;
            };
            if last.asks_the_same(&work.heard) {
                continue;
            }
            let place = if earlier.is_some_and(|it| it.heard.asks_the_same(&work.heard)) {
                // This part is told already, and stays as it is.
                last.place.clone()
            } else {
                let pressed = self.pressed.as_ref().filter(|pressed| {
                    pressed.gives(&work.judged)
                        || earlier.is_some_and(|earlier| pressed.gives(&earlier.judged))
                });
                pressed.map(|pressed| text::place(pressed.0))
            };
            let mut part = text::changed(place.as_deref(), last.name(), work.heard.name());
            // Git is not asked within a change, so no origin is known that has no checks to read.
            let lines = text::step(&Told {
                judged: &work.judged,
                reader: work.reader,
                checks: true,
                critical_apart: work.critical_apart,
            });
            if let Some(lines) = lines {
                part = format!("{part}\n{lines}");
            }
            let old_rounds = last.step.map(|(_, values)| values.rounds);
            let new_rounds = work.heard.step.map(|(_, values)| values.rounds);
            if old_rounds != new_rounds
                && let Some(max) = new_rounds
            {
                part.push_str(&format!("\nThis work has up to {max} review rounds."));
            }
            let about = work.key.as_deref().unwrap_or(text::WITHOUT_A_TASK);
            match parts.iter_mut().find(|(_, same)| *same == part) {
                Some((all, _)) => all.push(about),
                None => parts.push((vec![about], part)),
            }
            was.push(Heard {
                place,
                ..last.clone()
            });
        }
        let parts = parts.into_iter().map(|(about, part)| match now {
            [_] => part,
            _ => format!("{}\n{part}", text::about(&about)),
        });
        (parts.collect::<Vec<_>>().join("\n\n"), was)
    }
}

fn same_work<'a>(all: &'a [Work], work: &Work) -> Option<&'a Work> {
    all.iter().find(|other| other.heard.task == work.heard.task)
}
