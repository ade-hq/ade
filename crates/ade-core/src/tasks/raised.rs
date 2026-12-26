//! What goes one step up when it stays where it is (tasks.md 3.6): a question that nobody answers
//! and what happened to tasks and is not read. First the PM hears of it, then the person. Every
//! step is a `raised` row of the journal, so a restart repeats none, and the time runs from what is
//! stored.

use std::{slice, sync::Arc};

use super::{
    TaskFault, chain, mail,
    raised_text::{Answered, Unanswered, Unread},
};
use crate::{
    agents::waits::{self, Tab},
    ipc::{Caller, internal},
    notifications::Asks,
    store::{
        Change, Millis, Store,
        tasks::{Notice, PlainNotice, Stuck, TaskJournalEntry, TaskMutation, TaskRecord, millis},
    },
    supervisor::{Service, duty, timestamp},
    wire::{agents::AdapterState, events::SubscriptionData, tasks::*, terminals::WaitReason},
};

/// How long somebody has before it goes up.
const STEP: Millis = 15 * 60_000;
/// How long the turns of a role hold back that it does not read.
const HOLD: Millis = 60 * 60_000;

/// Why a step was not taken.
enum Untaken {
    /// Another program holds the database, and every further step would wait for it too.
    Held,
    /// For a reason of its own, which holds back no other step.
    Failed,
}

impl From<TaskFault> for Untaken {
    fn from(_: TaskFault) -> Self {
        Self::Failed
    }
}

/// Takes the steps that are due. True when it ended early because another program holds the
/// database.
pub(super) fn tick(service: &Arc<Service>, store: &mut Store, at: Millis) -> bool {
    let (Ok(questions), Ok(events)) = (store.waiting_questions(), store.unread_events()) else {
        service.trace("mail.steps_unreadable");
        return false;
    };
    let held = |taken: Result<(), Untaken>| {
        taken.is_err_and(|untaken| {
            service.trace("mail.step_failed");
            matches!(untaken, Untaken::Held)
        })
    };
    questions
        .iter()
        .any(|question| held(raise_question(service, store, question, at)))
        || cases(events)
            .iter()
            .any(|case| held(raise_unread(service, store, case, at)))
}

/// The unread events of one reader are one case, oldest first.
fn cases(events: Vec<Stuck>) -> Vec<Vec<Stuck>> {
    let mut cases: Vec<Vec<Stuck>> = Vec::new();
    for event in events {
        let known = cases
            .iter_mut()
            .find(|case| case[0].project_id == event.project_id && case[0].to == event.to);
        match known {
            Some(case) => case.push(event),
            None => cases.push(vec![event]),
        }
    }
    cases
}

fn raise_question(
    service: &Arc<Service>,
    store: &mut Store,
    question: &Stuck,
    at: Millis,
) -> Result<(), Untaken> {
    let from = question.pm_at.unwrap_or(question.since);
    if question.owner_at.is_some() || at < from + STEP {
        return Ok(());
    }
    // Somebody who was asked is on it, so the step has its time again.
    let noted = store.last_note_on(&question.id).map_err(|_| internal())?;
    if noted.is_some_and(|noted| at < noted + STEP) {
        return Ok(());
    }
    let asker = question.asker.as_deref();
    let pm = match question.pm_at {
        Some(_) => None,
        None => pm_beside(store, question, asker, &[role(&question.to), asker])?,
    };
    let mail = store
        .mail(&question.id)
        .map_err(|_| internal())?
        .ok_or_else(internal)?;
    let Some(pm) = pm else {
        // Read before the row ends the step: a read that fails leaves it to be tried again.
        let told = all_told(store, &question.to, slice::from_ref(question))?;
        write(service, store, &[Raised::to_owner(question, at)], None, at)?;
        if !told {
            mail::notify_owner(service, store, &mail.project_id, &mail.from, &mail.id);
        }
        return Ok(());
    };
    let task = task(store, question)?;
    let text = Unanswered {
        key: &task.summary.key,
        asker: &actor_name(store, &mail.from)?,
        asked: &name(store, &question.to)?,
        question: &mail.text,
        id: &question.id,
        sent: question.since,
        at,
    }
    .text();
    let notice = notice(TaskNoticeEvent::Unanswered, question, &pm, text);
    let row = Raised::to_pm(question, Some(&pm), at);
    write(service, store, &[row], Some(notice), at)
}

/// `case` holds what one reader has not read, oldest first, and at least one event.
fn raise_unread(
    service: &Arc<Service>,
    store: &mut Store,
    case: &[Stuck],
    at: Millis,
) -> Result<(), Untaken> {
    let first = &case[0];
    let pm_at = case.iter().filter_map(|event| event.pm_at).min();
    let owner_at = case.iter().filter_map(|event| event.owner_at).min();
    let pm = case.iter().find_map(|event| event.pm.as_deref());
    // An event that joins the case stands at its step at once, and nobody is told again.
    let mut joined = Vec::new();
    for event in case {
        let since = event.again_at.unwrap_or_default();
        if let (Some(taken), None) = (pm_at, event.pm_at) {
            joined.push(Raised::to_pm(event, pm, taken.max(since)));
        }
        if let (Some(taken), None) = (owner_at, event.owner_at) {
            joined.push(Raised::to_owner(event, taken.max(since)));
        }
    }
    if !joined.is_empty() {
        write(service, store, &joined, None, at)?;
    }
    if owner_at.is_some() {
        return Ok(());
    }
    let oldest = case
        .iter()
        .map(|event| event.since)
        .min()
        .unwrap_or(first.since);
    if at < pm_at.unwrap_or(oldest) + STEP {
        return Ok(());
    }
    let reader = role(&first.to);
    if at < oldest + HOLD
        && let Some(reader) = reader
    {
        match at_rest_since(store, reader, oldest)? {
            Some(rest) if at >= rest + STEP => {}
            _ => return Ok(()),
        }
    }
    let pm = match pm_at {
        Some(_) => None,
        None => pm_beside(store, first, reader, &[reader])?,
    };
    let Some(pm) = pm else {
        let rows: Vec<_> = case
            .iter()
            .map(|event| Raised::to_owner(event, at))
            .collect();
        // The person knows already that this role does not read: they were told of these letters,
        // or its own tab waits for them with something else. Read before the rows end the step: a
        // read that fails leaves it to be tried again.
        let known = all_told(store, &first.to, case)?
            || match reader {
                Some(reader) => waits(service, store, reader, at)?,
                None => false,
            };
        write(service, store, &rows, None, at)?;
        if !known {
            tell_owner(service, store, first)?;
        }
        return Ok(());
    };
    let oldest = case.iter().min_by_key(|event| event.since).unwrap_or(first);
    let task = task(store, oldest)?;
    let event = store
        .mail(&oldest.id)
        .map_err(|_| internal())?
        .and_then(|mail| mail.notice)
        .ok_or_else(internal)?
        .event;
    let text = Unread {
        reader: &name(store, &first.to)?,
        role: reader.is_some(),
        count: case.len(),
        key: &task.summary.key,
        oldest: event,
        sent: oldest.sent_at,
        at,
    }
    .text();
    let notice = notice(TaskNoticeEvent::Unread, oldest, &pm, text);
    // The notice stands at the row of the oldest event.
    let rows: Vec<_> = std::iter::once(oldest)
        .chain(case.iter().filter(|event| event.id != oldest.id))
        .map(|event| Raised::to_pm(event, Some(&pm), at))
        .collect();
    write(service, store, &rows, Some(notice), at)
}

/// When the last turn of the role ended, `None` while it is in one. What was over before `since`
/// holds nothing back, so a role with no turn after it has rested since then.
fn at_rest_since(store: &Store, role: &str, since: Millis) -> Result<Option<Millis>, TaskFault> {
    let generations = store
        .generations_after(role, since)
        .map_err(|_| internal())?;
    for (terminal, number, ended) in generations {
        let Some(adapter) = store
            .claude_generation(&terminal, number)
            .map_err(|_| internal())?
        else {
            continue;
        };
        if let Some(end) = &adapter.turn.end {
            return Ok(Some(end.at));
        }
        let working = matches!(
            adapter.binding.state,
            AdapterState::Starting | AdapterState::Running | AdapterState::WaitingApproval
        );
        if ended.is_none() && working {
            return Ok(None);
        }
        // Resumed or started without a turn: the turn before it is the last one.
        if adapter.began_turn() {
            return Ok(ended.or_else(|| millis(&adapter.binding.state_since).ok()));
        }
    }
    Ok(Some(since))
}

/// The tab of the role has a wait of its own (waiting.md 1), so the person knows that it does not
/// read. The wait `unread` says that only once its notice has told them, which `all_told` answers.
fn waits(service: &Service, store: &Store, role: &str, at: Millis) -> Result<bool, TaskFault> {
    let role = store.role(role).map_err(|_| internal())?;
    let Some(terminal) = role.and_then(|role| role.terminal_id) else {
        return Ok(false);
    };
    let Some(row) = store.terminal(&terminal).map_err(|_| internal())? else {
        return Ok(false);
    };
    let Some(adapter) = store
        .claude_generation(&terminal, row.generation)
        .map_err(|_| internal())?
    else {
        return Ok(false);
    };
    let tab = Tab {
        id: &terminal,
        project: row.project_id.as_deref(),
        state: row.state,
        generation: row.generation,
        binding: &adapter.binding,
        prompted: adapter.prompt_passed(),
        asked: service.pty.asked(&terminal, row.generation),
    };
    let wait = waits::read(store, &tab, at).map_err(|_| internal())?;
    Ok(wait.is_some_and(|wait| wait.reason != WaitReason::Unread))
}

fn tell_owner(service: &Arc<Service>, store: &Store, first: &Stuck) -> Result<(), TaskFault> {
    let project = store
        .project(&first.project_id)
        .map_err(|_| internal())?
        .ok_or_else(internal)?;
    let (name, row) = match &first.to {
        TaskHolder::Role { role_id } => {
            let role = store.mail_role(role_id).map_err(|_| internal())?;
            let (_, title, _) = role.ok_or_else(internal)?;
            (crate::role_titles::shown(&title).into(), role_id.clone())
        }
        // Two projects can have a session of one name.
        TaskHolder::Cli { session } => (session.clone(), format!("{}:{session}", project.id)),
    };
    service
        .notifications
        .owner_asked(service, Asks::Unread, (&project.name, &name), &row);
    Ok(())
}

/// Whether the notice of the idle agent has told the person of every one of these letters to `to`,
/// so that step 3 adds its rows without another one (waiting.md 4).
fn all_told(store: &Store, to: &TaskHolder, letters: &[Stuck]) -> Result<bool, TaskFault> {
    let Some(role) = role(to) else {
        return Ok(false);
    };
    let sent = letters.iter().map(|letter| letter.sent_at).min();
    let told = waits::told_letters(store, role, sent.unwrap_or_default());
    let told = told.map_err(|_| internal())?;
    Ok(letters.iter().all(|letter| told.contains(&letter.id)))
}

/// The PM that hears of it before the person: the one the policy of `policy_of` names, else the
/// project's one PM, and nobody when it is one of `involved`.
fn pm_beside(
    store: &Store,
    stuck: &Stuck,
    policy_of: Option<&str>,
    involved: &[Option<&str>],
) -> Result<Option<String>, TaskFault> {
    let pm = duty::pm_of(store, &stuck.project_id, policy_of).map_err(|_| internal())?;
    Ok(pm.filter(|pm| !involved.contains(&Some(pm.as_str()))))
}

/// One journal row: which message went to whom.
struct Raised<'a> {
    message: &'a Stuck,
    to: TaskRaisedTo,
    pm: Option<&'a str>,
    at: Millis,
}

impl<'a> Raised<'a> {
    fn to_pm(message: &'a Stuck, pm: Option<&'a str>, at: Millis) -> Self {
        Self {
            message,
            to: TaskRaisedTo::Pm,
            pm,
            at,
        }
    }

    fn to_owner(message: &'a Stuck, at: Millis) -> Self {
        Self {
            message,
            to: TaskRaisedTo::Owner,
            pm: None,
            at,
        }
    }
}

/// The rows, and the notice beside the first of them, in one transaction.
fn write(
    service: &Service,
    store: &mut Store,
    rows: &[Raised<'_>],
    mut notice: Option<Notice>,
    at: Millis,
) -> Result<(), Untaken> {
    let mut changes: Vec<(TaskRecord, TaskMutation)> = Vec::new();
    for row in rows {
        let known = changes
            .iter()
            .position(|(task, _)| task.summary.id == row.message.task_id);
        let index = match known {
            Some(index) => index,
            None => {
                changes.push((task(store, row.message)?, TaskMutation::default()));
                changes.len() - 1
            }
        };
        let (task, mutation) = &mut changes[index];
        task.summary.updated_at = timestamp(at);
        mutation.events.push(TaskJournalEntry {
            kind: TaskEventKind::Raised,
            by: TaskActor::Core,
            at: row.at,
            data: TaskEventData {
                assignment_id: row.message.assignment_id.clone(),
                message_id: Some(row.message.id.clone()),
                raised_to: Some(row.to),
                to: row.pm.map(|pm| TaskHolder::Role { role_id: pm.into() }),
                ..Default::default()
            },
        });
        mutation.notices.extend(notice.take());
    }
    let since = store.task_max_event().map_err(|_| internal())?;
    let changes: Vec<_> = changes
        .iter()
        .map(|(task, mutation)| Change::MutateTask(task, mutation))
        .collect();
    store.apply(&changes).map_err(|error| match error.busy() {
        true => Untaken::Held,
        false => Untaken::Failed,
    })?;
    super::publish(service, store, since);
    for row in rows {
        if let Ok(Some(message)) = store.mail(&row.message.id) {
            let data = Box::new(TaskMailUpdatedData { message });
            mail::publish(service, store, SubscriptionData::MailUpdated(data));
        }
    }
    Ok(())
}

fn notice(event: TaskNoticeEvent, about: &Stuck, pm: &str, text: String) -> Notice {
    let to = TaskHolder::Role { role_id: pm.into() };
    notice_to(event, about, to, text)
}

fn notice_to(event: TaskNoticeEvent, about: &Stuck, to: TaskHolder, text: String) -> Notice {
    Notice {
        to: Some(to),
        text,
        event_index: 0,
        data: TaskNotice {
            queued_dispatch_id: None,
            error: None,
            subject: None,
            message_id: Some(about.id.clone()),
            event,
            n: None,
            assignment_id: about.assignment_id.clone(),
            receipt_id: None,
            result: None,
            run: None,
        },
    }
}

/// What the one who was asked hears when `by` answers in their place, so that both do not decide
/// the same thing differently.
pub(super) fn answered(
    store: &Store,
    question: &TaskMail,
    by: &TaskActor,
    answer: &str,
    at: Millis,
) -> Result<Option<PlainNotice>, TaskFault> {
    let waiting = store.waiting_questions().map_err(|_| internal())?;
    let Some(asked) = waiting.into_iter().find(|asked| asked.id == question.id) else {
        return Ok(None);
    };
    if chain::actor_holder(by).as_ref() == Some(&asked.to) {
        return Ok(None);
    }
    let task = task(store, &asked)?;
    let text = Answered {
        key: &task.summary.key,
        by: &actor_name(store, by)?,
        asker: &actor_name(store, &question.from)?,
        question: &question.text,
        id: &question.id,
        answer,
        sent: asked.since,
        at,
    }
    .text();
    Ok(Some(PlainNotice {
        project_id: asked.project_id.clone(),
        task_id: asked.task_id.clone(),
        at,
        notice: notice_to(TaskNoticeEvent::Answered, &asked, asked.to.clone(), text),
    }))
}

fn task(store: &Store, about: &Stuck) -> Result<TaskRecord, TaskFault> {
    chain::find(store, &Caller::Owner, "mail.raise", &about.task_id)
}

fn role(holder: &TaskHolder) -> Option<&str> {
    match holder {
        TaskHolder::Role { role_id } => Some(role_id),
        TaskHolder::Cli { .. } => None,
    }
}

/// As the commands take it: the key of a role, `session:` and the name of a session.
fn name(store: &Store, holder: &TaskHolder) -> Result<String, TaskFault> {
    Ok(match holder {
        TaskHolder::Role { role_id } => store
            .mail_role(role_id)
            .map_err(|_| internal())?
            .map_or_else(|| "a removed role".into(), |(key, ..)| key),
        TaskHolder::Cli { session } => format!("session:{session}"),
    })
}

fn actor_name(store: &Store, actor: &TaskActor) -> Result<String, TaskFault> {
    chain::actor_holder(actor)
        .map_or_else(|| Ok("the person".into()), |holder| name(store, &holder))
}
