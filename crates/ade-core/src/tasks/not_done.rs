//! What a ready return left out (strictness.md 6). The core cannot tell whether the answer is
//! true: it asks for one, keeps it until the person has seen it, and shows it first.

use super::{TaskFault, board, denied, invalid};
use crate::{
    ipc::Caller,
    store::{
        Millis,
        tasks::{TaskJournalEntry, TaskRecord},
    },
    strictness::text,
    supervisor::timestamp,
    wire::tasks::{
        NOT_DONE_OP, TaskAssignment, TaskEventData, TaskNotDone, TaskPurpose, TaskReturnArgs,
        TaskReturnResult,
    },
};

/// Only for a connection that knows the field, and before anything is read or written.
pub(crate) fn require(args: &TaskReturnArgs) -> Result<(), TaskFault> {
    match (args.result, &args.not_done) {
        (TaskReturnResult::Ready, None) => Err(invalid(
            "/args/not_done",
            "A ready return says what it left out, or that everything is done",
        )),
        (TaskReturnResult::Blocked | TaskReturnResult::Declined, Some(_)) => Err(invalid(
            "/args/not_done",
            "Only a ready return says what it left out",
        )),
        _ => Ok(()),
    }
}

/// The first lines of the hand-in notice.
pub(crate) fn lines(items: Option<&[String]>) -> String {
    items
        .unwrap_or_default()
        .iter()
        .map(|item| format!("{}{item}\n", text::NOT_DONE))
        .collect()
}

/// Keep the answer of a ready return. `None`: an older client did not say.
pub(crate) fn settle(
    task: &mut TaskRecord,
    assignment: &TaskAssignment,
    answer: Option<&[String]>,
    at: Millis,
) {
    let stored = task.summary.not_done.as_ref();
    let earlier = stored
        .and_then(|stored| stored.items.as_deref())
        .unwrap_or_default();
    let seen_at = stored.and_then(|stored| stored.seen_at.clone());
    let items = match assignment.purpose {
        TaskPurpose::Review => return,
        TaskPurpose::Work => match answer {
            Some(answer) => Some(answer.to_vec()),
            // Nobody said that the missing part is there now.
            None if !earlier.is_empty() && seen_at.is_none() => return,
            None => None,
        },
        // A lead's or PM's return adds and takes nothing away.
        TaskPurpose::Lead | TaskPurpose::Plan => {
            let added: Vec<_> = answer
                .unwrap_or_default()
                .iter()
                .filter(|item| !earlier.contains(item))
                .cloned()
                .collect();
            if stored.is_some() && added.is_empty() {
                return;
            }
            answer.map(|_| [earlier, added.as_slice()].concat())
        }
    };
    // The person sees only what is new to them.
    let seen_at = seen_at.filter(|_| items.iter().flatten().all(|item| earlier.contains(item)));
    task.summary.not_done = Some(TaskNotDone {
        items,
        assignment_id: assignment.id.clone(),
        at: timestamp(at),
        seen_at,
    });
}

/// The person has seen the list of `shown`, also after the merge. `None`: there is nothing to
/// mark, as when they pressed on the phone a moment before, or when a return has changed the list
/// that was on the screen.
pub(crate) fn seen(
    caller: &Caller,
    task: &mut TaskRecord,
    shown: &str,
    at: Millis,
) -> Result<Option<TaskJournalEntry>, TaskFault> {
    if !matches!(caller, Caller::Owner) {
        return Err(denied(caller, NOT_DONE_OP, "owner_only"));
    }
    let Some(listed) = task.summary.not_done.as_mut().filter(|listed| {
        listed.at == shown
            && listed.seen_at.is_none()
            && listed.items.as_ref().is_some_and(|items| !items.is_empty())
    }) else {
        return Ok(None);
    };
    listed.seen_at = Some(timestamp(at));
    let data = TaskEventData {
        fields: Some(vec!["not_done.seen_at".into()]),
        ..TaskEventData::default()
    };
    board::activity(caller, task, at, data).map(Some)
}
